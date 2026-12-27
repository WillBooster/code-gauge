package tree

import (
	"log/slog"
	"os"
	"path/filepath"
	"slices"

	orbital "github.com/platform-engineering-labs/orbital-go"
	"github.com/platform-engineering-labs/orbital-go/repository"
)

// Every operation on a tree is to read it or to change it. One that only
// reads takes no lock and needs no more than to be able to read, which
// everybody can: what is in a tree's own directory is readable by all. One
// that changes the tree has to be run by the tree's owner, and holds the
// tree's lock until it is done, so that a tree has one change at a time.

const (
	// StateFile is the name of a tree's database, in its own directory.
	StateFile = "state.db"
	// LockFile is the name of the file a change to a tree locks, in its own
	// directory.
	LockFile = ".lock"
	// CacheDir is the name of a tree's cache, in its own directory.
	CacheDir = "cache"
)

// Access is what a tree is opened for.
type Access int

const (
	// ReadOnly is to read it.
	ReadOnly Access = iota
	// Writable is to change it.
	Writable
)

// MayWrite says whether the user user may change a tree that the user owner
// owns: a tree is changed by its owner and by nobody else.
//
// It fails with [orbital.CodePrivileged] for a tree that root owns and a user
// who is not root, which is the one that running again as root answers, and
// with [orbital.CodeNotOwner] for a tree that another user owns, root too:
// what root wrote in it, its owner could not change afterwards. A program
// that is run as root answers this with [BecomeOwner].
func MayWrite(tree string, owner, user uint32) error {
	switch {
	case owner == user:
		return nil
	case owner == 0:
		return errorf(orbital.CodePrivileged, "%s is owned by root: root privileges are required to change it", tree)
	case user == 0:
		return errorf(orbital.CodeNotOwner, "%s is owned by user %d: it must be changed as that user, not as root", tree, owner)
	}
	return errorf(orbital.CodeNotOwner, "%s is owned by user %d: only its owner can change it", tree, owner)
}

// Tree is a tree that is open. Close gives up its lock.
type Tree struct {
	root   string
	config Config
	access Access
	// channels is the channels every repository is read in, where they are
	// not those of its entry in the trust list, or nil.
	channels []repository.Channel
	// progress is what listens to what is done to the tree, or nil.
	progress Progress
	// logger is where what is done is logged, or nil for nowhere.
	logger *slog.Logger
	// lock is held for as long as the tree is open to be changed.
	lock *os.File
}

// Init makes a tree at root with the configuration config, and opens it to
// change it. The directory is made if it is not there.
//
// It fails with [orbital.CodeTreeExists] if root is a tree already, or has a
// .ops.
func Init(root string, config Config) (*Tree, error) {
	if _, err := NewConfig(config.Platform); err != nil {
		return nil, err
	}
	data := filepath.Join(root, DataDir)
	if _, err := os.Lstat(data); err == nil {
		return nil, errorf(orbital.CodeTreeExists, "a tree already exists at %s", root)
	}
	if err := os.MkdirAll(root, 0o755); err != nil {
		return nil, ioAt(root, err)
	}
	// each is made for everybody to read, whatever the mask of the process
	// is
	make := func(path string, mode os.FileMode, create func() error) error {
		if err := create(); err != nil {
			return ioAt(path, err)
		}
		if err := os.Chmod(path, mode); err != nil {
			return ioAt(path, err)
		}
		return nil
	}
	cache, lock := filepath.Join(data, CacheDir), filepath.Join(data, LockFile)
	if err := make(data, 0o755, func() error { return os.Mkdir(data, 0o755) }); err != nil {
		return nil, err
	}
	if err := make(cache, 0o755, func() error { return os.Mkdir(cache, 0o755) }); err != nil {
		return nil, err
	}
	if err := make(lock, 0o644, func() error { return os.WriteFile(lock, nil, 0o644) }); err != nil {
		return nil, err
	}
	// the database is there from the start, so that what only reads the
	// tree finds one
	state, err := OpenState(filepath.Join(data, StateFile), Writable)
	if err != nil {
		return nil, err
	}
	if err := state.Close(); err != nil {
		return nil, stateError(err)
	}
	// the configuration is what makes the directory a tree, and is written
	// last and whole
	staged, err := os.CreateTemp(data, ".tmp-*")
	if err != nil {
		return nil, ioAt(data, err)
	}
	defer os.Remove(staged.Name())
	_, err = staged.WriteString(config.PKL())
	if closing := staged.Close(); err == nil {
		err = closing
	}
	if err == nil {
		err = os.Chmod(staged.Name(), 0o644)
	}
	file := filepath.Join(data, TreeFile)
	if err == nil {
		err = os.Rename(staged.Name(), file)
	}
	if err != nil {
		return nil, ioAt(file, err)
	}
	return open(root, Writable, func(string) (Config, error) { return config, nil })
}

// InitGiven is [Init]: the tree that is opened has config as it was given,
// and nothing is evaluated. The Rust implementation reads the configuration
// of a tree it has made back from the file, and has this for a program that
// keeps the configuration itself. Here a tree that was just made is never
// read back, so the two are one, and this is for the program that says so.
func InitGiven(root string, config Config) (*Tree, error) { return Init(root, config) }

// OpenGiven is [Open], with the tree's configuration given and not read:
// tree.pkl is not evaluated, and config is what the tree is opened with. The
// directory is still a tree by having the file.
//
// This is for a program that keeps the configuration of its tree itself.
// What the file says is not looked at, so a configuration that differs from
// it is not noticed here.
//
// It fails as [Open] does, without what reading the configuration gives, and
// with [orbital.CodeInvalidPlatform] for a configuration that no tree may
// have.
func OpenGiven(root string, access Access, config Config) (*Tree, error) {
	if _, err := NewConfig(config.Platform); err != nil {
		return nil, err
	}
	return open(root, access, func(string) (Config, error) { return config, nil })
}

// Open opens the tree at root, and reads its configuration with load, which
// is given the path of the tree's tree.pkl. This package evaluates no Pkl:
// the loader that does is treefile.Config, of the package treefile.
//
// To read it, nothing is locked and nothing is asked of who runs this. To
// change it, whoever runs this must be the tree's owner, and the tree's lock
// is taken, and waited for while another change holds it.
//
// It fails with [orbital.CodeInvalidRequest] where load is nil, before
// anything else is looked at; with [orbital.CodeInvalidTree] if there is no
// tree at root; with what load gives; and with [orbital.CodePrivileged] and
// [orbital.CodeNotOwner] to change a tree that is not the user's: see
// [MayWrite].
func Open(root string, access Access, load ConfigLoader) (*Tree, error) {
	if load == nil {
		return nil, errorf(orbital.CodeInvalidRequest,
			"tree.pkl: no way to read the tree's configuration was given: give the configuration, or a loader such as treefile.Config")
	}
	return open(root, access, load)
}

// open opens a tree whose configuration load gives. A tree that was just
// made has the one it was made with, and needs no Pkl to be told it.
func open(root string, access Access, load ConfigLoader) (*Tree, error) {
	if !IsTree(root) {
		return nil, errorf(orbital.CodeInvalidTree, "invalid tree: no tree found at %s", root)
	}
	data := filepath.Join(root, DataDir)
	tree := &Tree{root: root, access: access}
	if access == Writable {
		// said before anything is waited for
		owner, err := ownerOf(root)
		if err != nil {
			return nil, err
		}
		if err := MayWrite(root, owner, uint32(os.Geteuid())); err != nil {
			return nil, err
		}
		path := filepath.Join(data, LockFile)
		// The file stays when the lock is given up: one that was deleted
		// could be locked by one change while the next made and locked
		// another of its name.
		lock, err := os.OpenFile(path, os.O_CREATE|os.O_WRONLY, 0o644)
		if err != nil {
			return nil, ioAt(path, err)
		}
		if err := lockFile(lock); err != nil {
			lock.Close()
			return nil, ioAt(path, err)
		}
		tree.lock = lock
	}
	// read once the lock is held, so that it is what the change sees
	config, err := load(filepath.Join(data, TreeFile))
	if err != nil {
		tree.Close()
		return nil, err
	}
	tree.config = config
	return tree, nil
}

// Close gives up the tree's lock, if it has it.
func (t *Tree) Close() error {
	if t.lock == nil {
		return nil
	}
	lock := t.lock
	t.lock = nil
	if err := lock.Close(); err != nil {
		return ioAt(lock.Name(), err)
	}
	return nil
}

// Root returns the directory the tree is in.
func (t *Tree) Root() string { return t.root }

// Config returns the tree's configuration.
func (t *Tree) Config() Config { return t.config }

// SetChannels says the channels every repository of the trust list is read
// in from here on, in the place of those of its entry: what the repositories
// have to install is then what they have in these. With nil, each is read in
// the channels of its entry again.
//
// Nothing is written: the trust list keeps the channels it has, and this is
// of the tree that is open and not of the tree.
//
// It fails with [orbital.CodeInvalidChannel] for channels that are not nil
// and are none at all, with nothing changed.
func (t *Tree) SetChannels(channels []repository.Channel) error {
	if channels == nil {
		t.channels = nil
		return nil
	}
	if len(channels) == 0 {
		return errorf(orbital.CodeInvalidChannel,
			"invalid channel: no channels were given to read the repositories in: at least one is required")
	}
	// in order, each once, as the trust list gives those of an entry
	said := slices.Clone(channels)
	slices.Sort(said)
	t.channels = slices.Compact(said)
	return nil
}

// ChannelsOf returns the channels a repository of the trust list is read
// in: those that were said for every repository, or where none were, those
// of its entry.
func (t *Tree) ChannelsOf(entry TrustEntry) []repository.Channel {
	if t.channels != nil {
		return t.channels
	}
	return entry.Channels
}

// SetLogger says where what is done to the tree is logged from here on. With
// nil, it is logged nowhere.
func (t *Tree) SetLogger(logger *slog.Logger) { t.logger = logger }

// Logger returns where what is done to the tree is logged: a logger that
// says nothing, where none was given.
func (t *Tree) Logger() *slog.Logger {
	if t.logger == nil {
		return slog.New(slog.DiscardHandler)
	}
	return t.logger
}

// SetConfig writes the tree's configuration again, as config. The platform
// is what a tree is for, and is not changed.
//
// It fails with [orbital.CodeReadOnly] on a tree that was opened to read,
// and with [orbital.CodeInvalidPlatform] where config is for another
// platform.
func (t *Tree) SetConfig(config Config) error {
	if t.access != Writable {
		return errorf(orbital.CodeReadOnly, "%s was opened read-only and cannot be changed", t.root)
	}
	if config.Platform != t.config.Platform {
		return errorf(orbital.CodeInvalidPlatform,
			"invalid platform %q: the tree was created for a different platform, which cannot be changed", config.Platform)
	}
	if config == t.config {
		return nil
	}
	data := t.DataDir()
	staged, err := os.CreateTemp(data, ".tmp-*")
	if err != nil {
		return ioAt(data, err)
	}
	defer os.Remove(staged.Name())
	_, err = staged.WriteString(config.PKL())
	if closing := staged.Close(); err == nil {
		err = closing
	}
	if err == nil {
		err = os.Chmod(staged.Name(), 0o644)
	}
	file := filepath.Join(data, TreeFile)
	if err == nil {
		err = os.Rename(staged.Name(), file)
	}
	if err != nil {
		return ioAt(file, err)
	}
	t.config = config
	t.Logger().Info("wrote tree configuration", "tree", t.root)
	return nil
}

// Access returns what the tree is open for.
func (t *Tree) Access() Access { return t.access }

// DataDir returns the tree's own directory, .ops.
func (t *Tree) DataDir() string { return filepath.Join(t.root, DataDir) }

// StatePath returns the tree's database.
func (t *Tree) StatePath() string { return filepath.Join(t.DataDir(), StateFile) }

// CacheDir returns the tree's cache.
func (t *Tree) CacheDir() string { return filepath.Join(t.DataDir(), CacheDir) }

// IsPrivileged reports whether root owns the tree, so that changing it needs
// root.
func (t *Tree) IsPrivileged() (bool, error) {
	owner, err := ownerOf(t.root)
	return owner == 0, err
}

// State opens the tree's database, as the tree is opened. Whoever opens it
// closes it.
func (t *Tree) State() (*State, error) { return OpenState(t.StatePath(), t.access) }

func (t *Tree) writable() error {
	if t.access != Writable {
		return errorf(orbital.CodeReadOnly, "%s was opened read-only and cannot be changed", t.root)
	}
	return nil
}
