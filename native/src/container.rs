use tree_sitter::Node;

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
    "namespace_definition",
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

const CPP_SCOPE_NODE_TYPES: &[&str] = &[
    "class_specifier",
    "namespace_definition",
    "struct_specifier",
    "union_specifier",
];

/// The names of the C++ namespaces and classes around `node`, outermost first, up to the function
/// enclosing it.
fn enclosing_cpp_scopes<'s>(
    node: Node<'_>,
    function_nodes: &KindSet,
    code: &'s Source<'_>,
    namespaces_only: bool,
    namespaces: &Namespaces<'_, '_>,
) -> Vec<&'s str> {
    let mut scopes = Vec::new();
    let mut current = namespaces.parent(node);
    while let Some(ancestor) = current {
        if crate::complexity::is_function_boundary(ancestor, function_nodes) {
            break;
        }
        let is_namespace = ancestor.kind_name() == "namespace_definition";
        if CPP_SCOPE_NODE_TYPES.contains(&ancestor.kind_name())
            && (is_namespace || !namespaces_only)
            && !is_transparent_namespace(ancestor)
        {
            match ancestor.child_by_field_name("name") {
                // `namespace a::b` names two scopes at once.
                Some(name) => scopes.extend(scope_names(name, code).into_iter().rev()),
                // An unnamed class ends the owner, as its members are reached through no name.
                None => break,
            }
        }
        current = namespaces.parent(ancestor);
    }
    scopes.reverse();
    scopes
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
    namespaces: &Namespaces<'_, '_>,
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
    namespaces: &Namespaces<'_, '_>,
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
    namespaces: &Namespaces<'_, '_>,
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
fn spell_cpp_scopes(scopes: Vec<&str>, namespaces: &Namespaces<'_, '_>) -> Option<String> {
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
pub struct Namespaces<'t, 's> {
    inline: Vec<(Vec<&'s str>, &'s str)>,
    guarded: rustc_hash::FxHashMap<usize, (Node<'t>, usize)>,
}

impl<'tree> Namespaces<'tree, '_> {
    // Directives can contain a scope change between two of their children.
    // Attach the individual declarations, never a whole conditional group.
    fn record_guarded_parent(&mut self, item: Node<'tree>, owner: Option<Node<'tree>>) {
        let Some(owner) = owner else { return };
        if item.kind_name().starts_with("preproc_") {
            return;
        }
        let parent = std::iter::successors(item.parent_node(), |node| node.parent_node())
            .find(|node| !node.kind_name().starts_with("preproc_"));
        if parent.is_some_and(|node| node.start_byte() < owner.start_byte()) {
            self.guarded.insert(item.id(), (owner, item.start_byte()));
        }
    }

    fn parent<'t>(&'t self, node: Node<'t>) -> Option<Node<'t>> {
        self.guarded
            .get(&node.id())
            .map(|&(owner, _)| owner)
            .or_else(|| node.parent_node())
    }
}

#[derive(Default)]
struct GuardedScopes<'t> {
    open: Vec<Node<'t>>,
    alternatives: Vec<Alternative<'t>>,
}

struct Alternative<'t> {
    end: usize,
    initial: Vec<Node<'t>>,
    prior: Vec<Node<'t>>,
}

pub fn find_namespaces<'t, 's>(root: Node<'t>, code: &'s Source<'_>) -> Namespaces<'t, 's> {
    let mut found = Namespaces::default();
    if crate::tree_index::language_name() != "cpp" {
        return found;
    }
    let mut guards = GuardedScopes::default();
    let mut pending = vec![(root, Vec::new(), None)];
    while let Some((item, path, branch_start)) = pending.pop() {
        guards.enter(item, branch_start);
        if item.kind_name() == "conditional_body_close" {
            guards.open.pop();
            continue;
        }
        found.record_guarded_parent(item, guards.open.last().copied());
        let (scope, path) = match item.kind_name() {
            "namespace_definition" => {
                let Some(body) = item.child_by_field_name("body") else {
                    continue;
                };
                (body, enter_namespace(item, &path, &mut found.inline, code))
            }
            "linkage_specification" => (item.child_by_field_name("body").unwrap_or(item), path),
            _ if holds_namespaces_without_scope(item) => (item, path),
            _ => continue,
        };
        if scope.kind_name() == "conditional_body_open" {
            guards.open.push(item);
        } else {
            pending.extend(named_children(scope).into_iter().rev().map(|child| {
                (
                    child,
                    path.clone(),
                    is_alternative_arm(child).then(|| guards.open.clone()),
                )
            }));
        }
    }
    guards.recover_closing_braces(&mut found, code);
    found
}

impl<'t> GuardedScopes<'t> {
    // Recovery can leave a namespace opener in the tree but consume its closing
    // brace as an error. Limit only those links by the lexical brace pairs.
    fn recover_closing_braces(&mut self, found: &mut Namespaces<'t, '_>, code: &Source<'_>) {
        self.finish_arms(usize::MAX);
        if self.open.is_empty() {
            return;
        }
        let mut ends = rustc_hash::FxHashMap::default();
        let mut starts = rustc_hash::FxHashMap::default();
        for owner in &self.open {
            if let Some(body) = owner.child_by_field_name("body") {
                starts.insert(code.utf8_offset(body.start_byte()), owner.id());
            }
        }
        crate::cpp::visit_brace_pairs(code.code, |start, end| {
            if let Some(&id) = starts.get(&start) {
                ends.insert(id, end);
            }
        });
        found.guarded.retain(|_, (owner, start)| {
            ends.get(&owner.id())
                .is_none_or(|&end| code.utf8_offset(*start) < end)
        });
    }

    fn finish_arms(&mut self, position: usize) {
        // A branch containing only includes or declarations contributes no braces.
        // Keep the last branch that changed the stack for code after the group.
        while self
            .alternatives
            .last()
            .is_some_and(|arm| arm.end <= position)
        {
            let arm = self.alternatives.pop().unwrap();
            if self.open == arm.initial {
                self.open = arm.prior;
            }
        }
    }

    fn enter(&mut self, item: Node<'t>, branch_start: Option<Vec<Node<'t>>>) {
        self.finish_arms(item.start_byte());
        if let Some(initial) = branch_start {
            // A branch without its own closing brace must not resurrect a scope
            // closed in the preceding arm of the same conditional.
            if self.open.len() < initial.len()
                && !named_children(item)
                    .iter()
                    .any(|child| child.kind_name() == "conditional_body_close")
            {
                return;
            }
            let prior = std::mem::replace(&mut self.open, initial.clone());
            self.alternatives.push(Alternative {
                end: item.end_byte(),
                initial,
                prior,
            });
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
    for (part, is_inline) in namespace_parts(name, is_transparent_namespace(namespace), code) {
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

fn is_alternative_arm(node: Node<'_>) -> bool {
    matches!(
        node.kind_name(),
        "preproc_else" | "preproc_elif" | "preproc_elifdef"
    )
}

fn holds_namespaces_without_scope(node: Node<'_>) -> bool {
    node.kind_name().starts_with("preproc_")
        || matches!(
            node.kind_name(),
            "translation_unit" | "declaration_list" | "export_declaration" | "ERROR"
        )
}

/// The nearest class-like declaration around the function, unless something between them makes
/// the function no member of it.
fn enclosing_owner(
    node: Node<'_>,
    function_nodes: &KindSet,
    code: &Source<'_>,
    namespaces: &Namespaces<'_, '_>,
) -> Option<String> {
    let mut current = namespaces.parent(node);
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
        if is_named_container(ancestor) {
            return spell_owner(ancestor, is_friend, function_nodes, code, namespaces);
        }
        current = namespaces.parent(ancestor);
    }
    None
}

fn spell_owner(
    container: Node<'_>,
    is_friend: bool,
    function_nodes: &KindSet,
    code: &Source<'_>,
    namespaces: &Namespaces<'_, '_>,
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
    // plain name, or the parts of `namespace a::b`, declare new ones even when they repeat an
    // enclosing name.
    let is_qualified_class = name.len() > 1 && container.kind_name() != "namespace_definition";
    if is_qualified_class && !is_friend {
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

fn is_named_container(ancestor: Node<'_>) -> bool {
    ancestor.is_named()
        && !is_transparent_namespace(ancestor)
        && CONTAINER_NODE_TYPES.contains(&ancestor.kind_name())
}

/// The members of an unnamed or inline C++ namespace are reached through the namespace around it,
/// which is how a definition outside it spells them.
fn is_transparent_namespace(node: Node<'_>) -> bool {
    node.kind_name() == "namespace_definition"
        && (node.child_by_field_name("name").is_none()
            || node
                .child(0)
                .is_some_and(|first| first.kind_name() == "inline"))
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
    let parts: Vec<Node<'_>> = named_children(name)
        .into_iter()
        .filter(|part| !part.is_extra())
        .collect();
    if name.kind_name() != "nested_namespace_specifier" || parts.is_empty() {
        return vec![node_text(name, code)];
    }
    parts
        .into_iter()
        .flat_map(|part| scope_names(part, code))
        .collect()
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
