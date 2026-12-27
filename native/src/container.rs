use tree_sitter::Node;

use crate::cpp::ScopeEvent;
use crate::functions::{
    find_pair_key_name, find_parallel_assignment_target, find_single_assignment_target,
    find_string_literal_content, find_value_binding, is_value_group, next_declarator,
    unwrap_transparent_value_wrappers,
};
use crate::tree_index::{KindSet, NodeExt};
use crate::util::{named_children, node_text, Source};

const CONTAINER_NODE_TYPES: &[&str] = &[
    "abstract_class_declaration",
    "class",
    "class_declaration",
    "class_definition",
    "class_specifier",
    "enum_declaration",
    "impl_item",
    "interface_declaration",
    "internal_module",
    "mod_item",
    "module",
    "object_declaration",
    "record_declaration",
    "union_declaration",
    "struct_declaration",
    "struct_specifier",
    "trait_item",
    "union_specifier",
];
/// Whether the function is declared, as a method or a named function is, rather than written as a
/// value (a lambda, a closure, a function expression).
fn is_function_declaration(node: Node<'_>) -> bool {
    let kind = node.kind_name();
    kind.ends_with("_declaration")
        || kind.ends_with("_definition")
        || matches!(
            kind,
            "function_item"
                | "getter"
                | "local_function_statement"
                | "method"
                | "secondary_constructor"
                | "setter"
                | "singleton_method"
        )
}

const CPP_SCOPE_NODE_TYPES: &[&str] = &["class_specifier", "struct_specifier", "union_specifier"];

fn enclosing_cpp_scopes<'s>(
    node: Node<'_>,
    function_nodes: &KindSet,
    code: &'s Source<'_>,
    namespaces_only: bool,
    namespaces: &Namespaces<'s>,
) -> Vec<&'s str> {
    let mut path = namespaces.at(node, code);
    let mut classes = Vec::new();
    for ancestor in std::iter::successors(node.parent_node(), |node| node.parent_node()) {
        if crate::complexity::is_function_boundary(ancestor, function_nodes) {
            path = &[];
            break;
        }
        if !namespaces_only && CPP_SCOPE_NODE_TYPES.contains(&ancestor.kind_name()) {
            let Some(name) = ancestor.child_by_field_name("name") else {
                path = &[];
                break;
            };
            classes.extend(scope_names(name, code).into_iter().rev());
        }
    }
    path.iter()
        .copied()
        .chain(classes.into_iter().rev())
        .collect()
}

/// The object a Ruby singleton method or singleton class names, unless it is `self`.
fn explicit_ruby_owner(object: Option<Node<'_>>, code: &Source<'_>) -> Option<String> {
    let text = node_text(object?, code);
    (text != "self").then(|| text.to_string())
}

/// The name of the declaration whose member a function is: the nearest class-like declaration
/// enclosing it or, for a function written as a value, the declaration binding it; the owner the
/// function names itself (a Go receiver, a C++ qualified declarator, the object of a Ruby singleton
/// method); or the path a JavaScript object literal holding it is bound to.
pub fn find_container_name(
    node: Node<'_>,
    function_nodes: &KindSet,
    code: &Source<'_>,
    namespaces: &Namespaces<'_>,
) -> Option<String> {
    let is_declared = is_function_declaration(node);
    // A function expression with a name of its own (`pick = function impl() {}`) is reported
    // under that name, which is no member of what binds the expression.
    if !is_declared && node.child_by_field_name("name").is_some() {
        return None;
    }
    let (holder, bound) = find_value_binding(node, code)?;
    let member = if holder.kind_name() == "pair" {
        holder
    } else {
        bound
    };
    if let Some(object) = member
        .parent_node()
        .filter(|parent| parent.kind_name() == "object")
    {
        return object_owner(object, function_nodes, code, namespaces);
    }
    // A function written as a value belongs to whatever it is passed or assigned to, which the
    // syntax can follow only where a declaration binds it (a class field, a constant of a
    // namespace); elsewhere it keeps the name of what it is bound to and has no owner.
    if !is_declared {
        // A parallel assignment binds the value to the target at its position.
        if is_value_group(holder) {
            let (assignment, target) = find_parallel_assignment_target(bound)?;
            return assigns_attribute(assignment, target)
                .then(|| enclosing_owner(assignment, function_nodes, code, namespaces))
                .flatten();
        }
        if !declares_binding(holder, bound) {
            return None;
        }
        // A C++ variable defined outside its class (`int (*Rules::pick)(int) = [] {}`) spells
        // its owner, as a function defined there does.
        return match find_qualified_declarator(holder) {
            Some(qualified) => {
                cpp_spelled_owner(holder, qualified, function_nodes, code, namespaces)
            }
            None => enclosing_owner(holder, function_nodes, code, namespaces),
        };
    }
    if let Some(receiver) = node.child_by_field_name("receiver") {
        return go_receiver_type(receiver, code);
    }
    if let Some(qualified) = find_qualified_declarator(node) {
        return cpp_spelled_owner(node, qualified, function_nodes, code, namespaces);
    }
    // A Ruby `def Other.decide` belongs to the object it names rather than to the class around it.
    explicit_ruby_owner(node.child_by_field_name("object"), code)
        .or_else(|| enclosing_owner(node, function_nodes, code, namespaces))
}

/// Whether `holder` declares the name its value `bound` is bound to, as a field, a property, or a
/// variable does.
fn declares_binding(holder: Node<'_>, bound: Node<'_>) -> bool {
    let kind = holder.kind_name();
    if kind == "assignment" {
        return find_single_assignment_target(holder)
            .is_some_and(|target| assigns_attribute(holder, target))
            && holder
                .child_by_field_name("right")
                .is_some_and(|value| value.id() == bound.id());
    }
    kind.ends_with("_declarator")
        || kind.ends_with("_declaration")
        || kind.ends_with("_definition")
        || matches!(kind, "const_item" | "static_item")
}

/// Whether an assignment declares `target` as an attribute of the class around it: a Python class
/// does by assigning to a plain name and a Ruby one a constant, while a plain name assigned in a
/// Ruby class body is a local variable of that body.
fn assigns_attribute(assignment: Node<'_>, target: Node<'_>) -> bool {
    match target.kind_name() {
        // Only Python wraps an assignment in an `expression_statement`, a chain (`e = f = ...`)
        // in that of its outermost assignment.
        "identifier" => {
            let mut outermost = assignment;
            while let Some(outer) = outermost
                .parent_node()
                .filter(|outer| outer.kind_name() == "assignment")
            {
                outermost = outer;
            }
            outermost
                .parent_node()
                .is_some_and(|statement| statement.kind_name() == "expression_statement")
        }
        "constant" => true,
        _ => false,
    }
}

/// The path a JavaScript object literal is bound to, which its members are reached through:
/// `api` for `const api = { ... }`, `Rules.handlers` for a field of a class, `api.admin` for the
/// value of a property, `module.exports` for an assignment. An object passed or returned is bound
/// to nothing the syntax names.
fn object_owner(
    object: Node<'_>,
    function_nodes: &KindSet,
    code: &Source<'_>,
    namespaces: &Namespaces<'_>,
) -> Option<String> {
    let bound = unwrap_transparent_value_wrappers(object);
    let holder = bound.parent_node()?;
    let is_value = |field: &str| {
        holder
            .child_by_field_name(field)
            .is_some_and(|value| value.id() == bound.id())
    };
    match holder.kind_name() {
        "variable_declarator" | "field_definition" if is_value("value") => {
            let name = holder.child_by_field_name("name")?;
            // A field may be named by a literal (`"handlers" = {}`); a computed name or a
            // destructuring pattern names nothing.
            let name = match name.kind_name() {
                "string" => find_string_literal_content(name, code)?,
                "number" => node_text(name, code).to_string(),
                kind if kind.ends_with("identifier") => node_text(name, code).to_string(),
                _ => return None,
            };
            Some(
                match enclosing_owner(holder, function_nodes, code, namespaces) {
                    Some(owner) => format!("{owner}.{name}"),
                    None => name,
                },
            )
        }
        "pair" if is_value("value") => {
            let outer = holder
                .parent_node()
                .filter(|outer| outer.kind_name() == "object")?;
            let owner = object_owner(outer, function_nodes, code, namespaces)?;
            Some(format!("{owner}.{}", find_pair_key_name(holder, code)?))
        }
        "assignment_expression" if is_value("right") => holder
            .child_by_field_name("left")
            .and_then(|target| member_path(target, code)),
        _ => None,
    }
}

/// A name or a chain of property accesses on one (`exports`, `Rules.prototype`, `this.handlers`),
/// spelled without the comments and line breaks its source may hold.
fn member_path(node: Node<'_>, code: &Source<'_>) -> Option<String> {
    match node.kind_name() {
        "identifier" | "this" => Some(node_text(node, code).to_string()),
        "member_expression" => {
            let object = member_path(node.child_by_field_name("object")?, code)?;
            let property = node
                .child_by_field_name("property")
                .filter(|property| property.kind_name() == "property_identifier")?;
            Some(format!("{object}.{}", node_text(property, code)))
        }
        _ => None,
    }
}

/// A Go method is declared outside its type and names it as its receiver, `(r *Rules)` or
/// `(r Rules[T])`.
fn go_receiver_type(receiver: Node<'_>, code: &Source<'_>) -> Option<String> {
    let mut receiver_type = named_children(receiver)
        .into_iter()
        .find_map(|parameter| parameter.child_by_field_name("type"))?;
    while receiver_type.kind_name() != "type_identifier" {
        receiver_type = receiver_type
            .child_by_field_name("type")
            .or_else(|| named_children(receiver_type).into_iter().next())?;
    }
    Some(node_text(receiver_type, code).to_string())
}

/// A C++ method defined outside its class names it in its declarator, `int Rules::decide()`.
fn find_qualified_declarator(node: Node<'_>) -> Option<Node<'_>> {
    let mut declarator = node.child_by_field_name("declarator");
    while let Some(inner) = declarator {
        if inner.kind_name() == "qualified_identifier" {
            return Some(inner);
        }
        declarator = next_declarator(inner);
    }
    None
}

fn cpp_spelled_owner(
    node: Node<'_>,
    qualified: Node<'_>,
    function_nodes: &KindSet,
    code: &Source<'_>,
    namespaces: &Namespaces<'_>,
) -> Option<String> {
    // A nested name (`ns::Rules::decide`) nests in its `name` field; the scopes on the way to the
    // innermost name are the owner. The name itself may hold `::` too (`operator std::string`), so
    // the text is not split.
    let mut scopes = Vec::new();
    // `::ns::Rules::decide` starts at the global namespace, whatever encloses it.
    let is_absolute = qualified.child_by_field_name("scope").is_none();
    let mut current = qualified;
    while current.kind_name() == "qualified_identifier" {
        if let Some(scope) = current.child_by_field_name("scope") {
            // `Rules<T>::decide` belongs to the class its definition names `Rules`.
            let named = scope.child_by_field_name("name").unwrap_or(scope);
            scopes.push(node_text(named, code));
        }
        current = current.child_by_field_name("name")?;
    }
    // A definition inside `namespace ns { ... }` belongs to that namespace too, which it may also
    // spell out (`ns::Rules::decide` inside `namespace ns`).
    let owner = if is_absolute {
        Vec::new()
    } else {
        enclosing_cpp_scopes(node, function_nodes, code, false, namespaces)
    };
    spell_cpp_scopes(merge_cpp_scopes(owner, scopes), namespaces)
}

/// The scopes as an owner, without the inline namespaces the file declares: one adds nothing when
/// spelled (`mylib::v2::Thing` is `mylib::Thing`), as it adds nothing around a definition, while a
/// plain namespace of the same name elsewhere stays.
fn spell_cpp_scopes(scopes: Vec<&str>, namespaces: &Namespaces<'_>) -> Option<String> {
    let mut resolved: Vec<&str> = Vec::new();
    for scope in scopes {
        let is_inline = namespaces
            .inline
            .iter()
            .any(|(path, name)| *name == scope && *path == resolved);
        if !is_inline {
            resolved.push(scope);
        }
    }
    (!resolved.is_empty()).then(|| resolved.join("::"))
}

#[derive(Default)]
pub struct Namespaces<'s> {
    inline: Vec<(Vec<&'s str>, &'s str)>,
    paths: Vec<Namespace<'s>>,
    changes: Vec<(usize, usize)>,
}

#[derive(Default)]
struct Namespace<'s> {
    parent: Scope,
    names: Vec<&'s str>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Scope {
    depth: usize,
    path: usize,
}

impl<'s> Namespaces<'s> {
    fn at(&self, node: Node<'_>, code: &Source<'_>) -> &[&'s str] {
        if self.changes.is_empty() {
            return &[];
        }
        let at = code.cpp_offset(node.start_byte());
        let end = self.changes.partition_point(|&(offset, _)| offset <= at);
        self.changes[..end]
            .last()
            .map_or(&[], |&(_, path)| &self.paths[path].names)
    }
}

pub fn find_namespaces<'s>(root: Node<'_>, code: &'s Source<'_>) -> Namespaces<'s> {
    let openings = namespace_openings(root, code);
    if openings.is_empty() {
        return Namespaces::default();
    }
    let mut found = Namespaces {
        paths: vec![Namespace::default()],
        ..Namespaces::default()
    };
    let mut current = Scope::default();
    let mut branches = Branches::default();
    crate::cpp::visit_scope_events(code.cpp_text(), |at, event| {
        let before = current.path;
        match event {
            ScopeEvent::Open => {
                if let Some(&node) = openings.get(&at) {
                    let names = enter_namespace(
                        node,
                        &found.paths[current.path].names,
                        &mut found.inline,
                        code,
                    );
                    found.paths.push(Namespace {
                        parent: current,
                        names,
                    });
                    current.path = found.paths.len() - 1;
                }
                current.depth += 1;
            }
            ScopeEvent::Close => {
                current.depth = current.depth.saturating_sub(1);
                let parent = found.paths[current.path].parent;
                if current.depth == parent.depth {
                    current = parent;
                }
            }
            ScopeEvent::If => branches.start(current),
            ScopeEvent::Else => branches.next(&mut current),
            ScopeEvent::Endif => branches.finish(&mut current),
        }
        if current.path != before {
            found.changes.push((at, current.path));
        }
    });
    found
}

fn namespace_openings<'t>(
    root: Node<'t>,
    code: &Source<'_>,
) -> rustc_hash::FxHashMap<usize, Node<'t>> {
    let mut openings = rustc_hash::FxHashMap::default();
    if crate::tree_index::language_name() != "cpp" {
        return openings;
    }
    crate::tree_index::visit_named_nodes(root, |node| {
        if node.kind_name() == "namespace_definition" {
            if let Some(body) = node.child_by_field_name("body") {
                openings.insert(code.cpp_offset(body.start_byte()), node);
            }
        }
    });
    openings
}

#[derive(Default)]
struct Branches(Vec<(Scope, Scope)>);

impl Branches {
    fn start(&mut self, initial: Scope) {
        self.0.push((initial, initial));
    }

    fn next(&mut self, current: &mut Scope) {
        if let Some((initial, previous)) = self.0.last_mut() {
            if current != initial {
                *previous = *current;
            }
            *current = *initial;
        }
    }

    // When the last arm has no net brace change, the last arm that changed
    // scope determines the path after #endif.
    fn finish(&mut self, current: &mut Scope) {
        if let Some((initial, previous)) = self.0.pop() {
            if *current == initial {
                *current = previous;
            }
        }
    }
}

/// The enclosing scopes followed by the spelled ones, which take over from the innermost
/// enclosing scope they start with, as name lookup finds that one first: `ns::Rules` spelled
/// inside `namespace ns` is `ns::Rules`.
fn merge_cpp_scopes<'s>(mut enclosing: Vec<&'s str>, spelled: Vec<&'s str>) -> Vec<&'s str> {
    let restart = enclosing
        .iter()
        .rposition(|scope| Some(scope) == spelled.first());
    enclosing.truncate(restart.unwrap_or(enclosing.len()));
    enclosing.extend(spelled);
    enclosing
}

/// Records the inline parts of the namespace's name and returns the path of its members.
fn enter_namespace<'s>(
    namespace: Node<'_>,
    path: &[&'s str],
    found: &mut Vec<(Vec<&'s str>, &'s str)>,
    code: &'s Source<'_>,
) -> Vec<&'s str> {
    let mut inner_path = path.to_vec();
    let Some(name) = namespace.child_by_field_name("name") else {
        return inner_path;
    };
    for (part, is_inline) in namespace_parts(
        name,
        namespace
            .child(0)
            .is_some_and(|first| first.kind_name() == "inline"),
        code,
    ) {
        if is_inline {
            found.push((inner_path.clone(), part));
        } else {
            inner_path.push(part);
        }
    }
    inner_path
}

/// The parts of a namespace's name, each with whether it is inline: the namespace itself when
/// declared `inline namespace v2`, or a part of C++20's `namespace a::inline v2`.
fn namespace_parts<'s>(
    name: Node<'_>,
    is_inline: bool,
    code: &'s Source<'_>,
) -> Vec<(&'s str, bool)> {
    if name.kind_name() != "nested_namespace_specifier" {
        return vec![(node_text(name, code), is_inline)];
    }
    let mut parts = Vec::new();
    let mut follows_inline = false;
    for child in crate::util::all_children(name) {
        // A comment between `inline` and the name is no part and does not end the marking.
        if child.is_extra() {
            continue;
        }
        if child.is_named() {
            parts.extend(namespace_parts(child, follows_inline, code));
        }
        follows_inline = child.kind_name() == "inline";
    }
    parts
}

/// The nearest class-like declaration around the function, unless something between them makes
/// the function no member of it.
fn enclosing_owner(
    node: Node<'_>,
    function_nodes: &KindSet,
    code: &Source<'_>,
    namespaces: &Namespaces<'_>,
) -> Option<String> {
    let mut current = node.parent_node();
    // A C++ friend defined in a class belongs to the scopes around that class.
    let mut is_friend = false;
    while let Some(ancestor) = current {
        is_friend |= ancestor.kind_name() == "friend_declaration";
        // A method inside `class << Other` belongs to Other; `class << self` leaves the class
        // around it.
        if ancestor.kind_name() == "singleton_class" {
            if let Some(owner) = explicit_ruby_owner(ancestor.child_by_field_name("value"), code) {
                return Some(owner);
            }
        }
        if crate::complexity::is_function_boundary(ancestor, function_nodes)
            || ends_membership(ancestor)
        {
            return None;
        }
        if ancestor.is_named() && CONTAINER_NODE_TYPES.contains(&ancestor.kind_name()) {
            return spell_owner(ancestor, is_friend, function_nodes, code, namespaces);
        }
        current = ancestor.parent_node();
    }
    spell_cpp_scopes(namespaces.at(node, code).to_vec(), namespaces)
}

fn spell_owner(
    container: Node<'_>,
    is_friend: bool,
    function_nodes: &KindSet,
    code: &Source<'_>,
    namespaces: &Namespaces<'_>,
) -> Option<String> {
    let name = scope_names(container_name_node(container)?, code);
    if name.iter().any(|part| part.is_empty()) {
        return None;
    }
    if !CPP_SCOPE_NODE_TYPES.contains(&container.kind_name()) {
        return Some(name.join("::"));
    }
    // C++ spells an owner with the namespaces and classes around it (`ns::Rules`), as a definition
    // outside them has to. A friend has namespace scope, whatever classes its declaring class is
    // nested in.
    let mut owner = enclosing_cpp_scopes(container, function_nodes, code, is_friend, namespaces);
    // Only a class spelled with a qualifier (`class ns::Box<int>`) refers to scopes that exist; a
    // plain name declares a new one even when it repeats an enclosing name.
    if name.len() > 1 && !is_friend {
        owner = merge_cpp_scopes(owner, name);
    } else if !is_friend {
        owner.extend(name);
    }
    spell_cpp_scopes(owner, namespaces)
}

/// A function local to an initializer block, or a member of an object literal or of an anonymous
/// class (a class body whose parent declares no type) is no
/// member of the named type around it.
fn ends_membership(ancestor: Node<'_>) -> bool {
    ancestor.kind_name() == "object"
        || crate::measure::is_initializer_block(ancestor)
        || (ancestor.kind_name() == "class_body"
            && ancestor
                .parent_node()
                // A Kotlin companion's members are reached through the class it accompanies.
                .is_none_or(|owner| {
                    owner.kind_name() != "companion_object"
                        && !CONTAINER_NODE_TYPES.contains(&owner.kind_name())
                }))
}

/// The identifiers a name consists of: one, or those of a C++ `a::b`, whose separators, spacing,
/// and comments are no part of it.
fn scope_names<'s>(name: Node<'_>, code: &'s Source<'_>) -> Vec<&'s str> {
    // A specialization `class Box<int>` is named by its template, as `Box<int>::get` is spelled.
    if name.kind_name() == "template_type" {
        if let Some(template) = name.child_by_field_name("name") {
            return scope_names(template, code);
        }
    }
    // `class ns::Box<int>` spells its namespace in front of the name.
    if name.kind_name() == "qualified_identifier" {
        return ["scope", "name"]
            .into_iter()
            .filter_map(|field| name.child_by_field_name(field))
            .flat_map(|part| scope_names(part, code))
            .collect();
    }
    vec![node_text(name, code)]
}

fn container_name_node(container: Node<'_>) -> Option<Node<'_>> {
    // A Rust `impl` names its type in the `type` field, where `Pass<'a>` in turn wraps the name in
    // a `generic_type`.
    container.child_by_field_name("name").or_else(|| {
        let implemented = container.child_by_field_name("type")?;
        implemented
            .child_by_field_name("type")
            .or(Some(implemented))
    })
}
