use crate::halstead::{count_halstead, is_atomic_operand, measure_halstead, OPERAND_KINDS};
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::complexity::{is_lambda_body_block, measure_function_body_metrics, LanguageSets};
use crate::dep_degree::measure_dep_degrees;
use crate::duplication::{
    collect_cross_file_file_data, hash_text, measure_duplication, tokenize, DuplicationSettings,
    TokenizedSource,
};
use crate::functions::{count_parameters, find_function_name, is_implemented_function};
use crate::languages::LanguageDefinition;
use crate::tree_index::{visit_named_nodes, KindSet, NodeExt, TreeIndex};
use crate::types::{
    CrossFileFileData, FunctionMetrics, HalsteadCounts, LineMetrics, NativeMetrics,
};
use crate::util::{
    all_children, is_js_whitespace, is_token, named_children, node_text, split_lines, Source,
};

pub fn measure(
    code: &str,
    language: &LanguageDefinition,
    include_syntax_tree: bool,
    include_cross_file_data: bool,
    duplication_settings: &DuplicationSettings,
) -> Result<NativeMetrics, String> {
    let normalized = normalize_line_endings(code, language.name);
    let (tree, mut physical) = parse_source(&normalized, language)?;
    let directives = crate::preprocessor::read(&physical, language.name)?;
    let plan = directives
        .as_ref()
        .map(|directives| {
            let plan = crate::conditional::Plan::new(directives, &physical, language)?;
            if language.name == "cpp" && physical.cpp_text().contains("namespace") {
                physical.set_inactive_regions(directives.inactive_regions(&plan.selections));
            }
            Ok::<_, String>(plan)
        })
        .transpose()?;
    let mut metrics = measure_source(
        &tree,
        &physical,
        language,
        include_syntax_tree,
        include_cross_file_data,
        duplication_settings,
    )?;
    let deferred = physical.inactive_cpp.is_some().then_some(tree);
    if let Some(plan) = plan {
        let file = apply_configurations(
            &mut metrics.functions,
            &physical,
            language,
            false,
            &plan,
            deferred.as_ref(),
        )?;
        metrics.cyclomatic_complexity = file.cyclomatic;
        metrics.cognitive_complexity = file.cognitive;
        metrics.nesting_depth = file.nesting;
        metrics.max_cognitive_complexity = metrics
            .functions
            .iter()
            .map(|f| f.cognitive_complexity)
            .max()
            .unwrap_or(0);
    }
    Ok(metrics)
}

fn normalize_line_endings<'a>(code: &'a str, language: &str) -> std::borrow::Cow<'a, str> {
    if !matches!(language, "c" | "cpp" | "csharp") {
        return code.into();
    }
    let mut normalized = std::borrow::Cow::Borrowed(code);
    for (pos, _) in code.match_indices('\r') {
        if code.as_bytes().get(pos + 1) != Some(&b'\n') {
            normalized.to_mut().replace_range(pos..pos + 1, "\n");
        }
    }
    normalized
}

fn measure_source(
    tree: &tree_sitter::Tree,
    code: &Source<'_>,
    language: &LanguageDefinition,
    include_syntax_tree: bool,
    include_cross_file_data: bool,
    duplication_settings: &DuplicationSettings,
) -> Result<NativeMetrics, String> {
    let _index = TreeIndex::new(tree, language)?;
    let root = tree.root_node();
    let sets = LanguageSets::of(language);

    let mut candidates = Vec::new();
    let (lines, code_line_numbers) = visit_nodes_and_classify_lines(code, root, |node| {
        if sets.function_nodes.contains(node) || INITIALIZER_KINDS.contains(node) {
            candidates.push(node);
        }
    });
    let (configured, halstead_counts) =
        measure_functions(root, code, language, candidates, None, false, None);
    let function_metrics = configured.functions;
    let tokenized = tokenize(root, code);

    let metrics = NativeMetrics {
        language: language.name.to_string(),
        bytes: code.code.len(),
        lines,
        code_line_numbers: {
            let mut sorted: Vec<usize> = code_line_numbers.iter().copied().collect();
            sorted.sort_unstable();
            sorted
        },
        // McCabe's v = e - n + 2p over the file's components: every function, every initializer
        // block, and the module body when the file runs top-level code; decisions outside functions
        // belong to the file.
        cyclomatic_complexity: configured.cyclomatic_complexity,
        cognitive_complexity: configured.cognitive_complexity,
        max_cognitive_complexity: function_metrics
            .iter()
            .map(|function| function.cognitive_complexity)
            .max()
            .unwrap_or(0),
        nesting_depth: configured.nesting_depth,
        ncss_count: configured.ncss,
        duplication: measure_duplication(&tokenized, &code_line_numbers, duplication_settings),
        cross_file_data: include_cross_file_data.then(|| {
            to_cross_file_data(
                &tokenized,
                &code_line_numbers,
                duplication_settings.min_tokens,
            )
        }),
        halstead_counts: halstead_counts.expect("physical file measures Halstead counts"),
        functions: function_metrics,
        syntax_tree: include_syntax_tree.then(|| root.to_sexp()),
    };
    Ok(metrics)
}

pub(crate) type PhysicalFunctions<'a> = FxHashMap<(usize, Option<String>), &'a FunctionMetrics>;

pub(crate) struct Configuration {
    pub global_statements: usize,
    pub functions: Vec<FunctionMetrics>,
    pub cyclomatic_complexity: u64,
    pub cognitive_complexity: u64,
    pub nesting_depth: u64,
    ncss: u64,
    recording: Option<crate::recording::Recording>,
}

fn apply_configurations(
    functions: &mut Vec<FunctionMetrics>,
    physical: &Source<'_>,
    language: &LanguageDefinition,
    include_tokens: bool,
    plan: &crate::conditional::Plan<'_>,
    deferred: Option<&tree_sitter::Tree>,
) -> Result<crate::conditional::FileComplexity, String> {
    let originals: PhysicalFunctions = functions
        .iter()
        .map(|f| ((f.anchor, f.name.clone()), f))
        .collect();
    let mut counts = crate::conditional_counts::ConditionalCounts::new(physical);
    let mut merged = crate::conditional::Merged::default();
    for selection in &plan.selections {
        let text = plan.text(selection);
        let configuration = measure_projection(
            &text,
            language,
            Some(&originals),
            include_tokens,
            Some((plan, selection)),
            |node, function, code| {
                if let Some(counts) = &mut counts {
                    counts.observe(
                        node,
                        function,
                        code,
                        &selection.conditions,
                        LanguageSets::of(language),
                    );
                }
            },
        )?
        .0;
        plan.merge(
            &mut merged,
            selection,
            crate::conditional::Measured {
                recording: configuration.recording.unwrap_or_default(),
                functions: configuration.functions,
                global_statements: configuration.global_statements,
            },
        );
    }
    drop(originals);
    if let Some(tree) = deferred {
        let disputed = merged.assign_owners(functions);
        if !disputed.is_empty() {
            resolve_disputed_owners(tree, language, physical, functions, disputed)?;
        }
    }
    let file = merged.finish(functions);
    if let Some(counts) = counts {
        counts.apply(functions);
    }
    Ok(file)
}

fn resolve_disputed_owners(
    tree: &tree_sitter::Tree,
    language: &LanguageDefinition,
    source: &Source<'_>,
    functions: &mut [FunctionMetrics],
    disputed: FxHashMap<usize, usize>,
) -> Result<(), String> {
    let _index = TreeIndex::new(tree, language)?;
    let sets = LanguageSets::of(language);
    let namespaces = crate::container::find_namespaces(source);
    visit_named_nodes(tree.root_node(), |node| {
        if measured_function(node, sets) {
            let anchor = crate::functions::function_anchor(node);
            if let Some(&index) = disputed.get(&anchor) {
                functions[index].container_name = crate::container::find_container_name(
                    node,
                    &sets.function_nodes,
                    source,
                    &namespaces,
                );
            }
        }
    });
    Ok(())
}

fn measure_projection<'a>(
    code: &'a str,
    language: &LanguageDefinition,
    original: Option<&PhysicalFunctions<'_>>,
    include_tokens: bool,
    plan: Option<(
        &crate::conditional::Plan<'_>,
        &crate::preprocessor::Selection,
    )>,
    mut observe: impl FnMut(Node<'_>, &FunctionMetrics, &Source<'_>),
) -> Result<(Configuration, Source<'a>), String> {
    let (tree, source) = parse_source(code, language)?;
    let _index = TreeIndex::new(&tree, language)?;
    let root = tree.root_node();
    let sets = LanguageSets::of(language);
    let mut candidates = Vec::new();
    visit_named_nodes(root, |node| {
        if sets.function_nodes.contains(node) || INITIALIZER_KINDS.contains(node) {
            candidates.push(node);
        }
    });
    let function_nodes: Vec<_> = candidates
        .iter()
        .copied()
        .filter(|&n| measured_function(n, sets))
        .collect();
    let measure = |scan: Option<&crate::complexity::Scan<'_>>| {
        measure_functions(
            root,
            &source,
            language,
            candidates,
            original,
            include_tokens,
            scan,
        )
        .0
    };
    let configuration = match plan {
        Some((plan, selection)) => plan.scan(selection, root, |scan| measure(Some(scan))),
        None => measure(None),
    };
    for (node, function) in function_nodes.into_iter().zip(&configuration.functions) {
        observe(node, function, &source);
    }
    Ok((configuration, source))
}

fn measured_function(node: Node<'_>, sets: &LanguageSets) -> bool {
    sets.function_nodes.contains(node)
        && !is_lambda_body_block(node)
        && is_implemented_function(node)
}

// code-gauge-allow functionParameterCount -- a configuration passes its scan beside the physical functions that the other options already describe
fn measure_functions<'t>(
    root: Node<'t>,
    code: &Source<'_>,
    language: &LanguageDefinition,
    candidates: Vec<Node<'t>>,
    original: Option<&PhysicalFunctions<'_>>,
    include_tokens: bool,
    scan: Option<&crate::complexity::Scan<'_>>,
) -> (Configuration, Option<HalsteadCounts>) {
    let sets = LanguageSets::of(language);
    let functions: Vec<Node<'_>> = candidates
        .iter()
        .copied()
        .filter(|&node| measured_function(node, sets))
        .collect();

    let mut body_metrics = physical_body_metrics(root, code, sets, scan);
    let (file_counts, mut halstead, dep_degrees) = if original.is_none() {
        let (file_counts, halstead) = measure_halstead(root, &functions, code);
        (
            Some(file_counts),
            halstead,
            measure_dep_degrees(root, &functions, code, &sets.function_nodes),
        )
    } else {
        (None, FxHashMap::default(), FxHashMap::default())
    };
    let namespaces = (!include_tokens && code.inactive_cpp.is_none())
        .then(|| crate::container::find_namespaces(code));
    let function_metrics: Vec<FunctionMetrics> = functions
        .iter()
        .map(|node| {
            let body_metrics = body_metrics
                .by_function
                .get(&node.id())
                .expect("every collected function node opens a frame in the body-metrics pass");
            let name = find_function_name(*node, code);
            let container_name = name.as_ref().and_then(|_| {
                crate::container::find_container_name(
                    *node,
                    &sets.function_nodes,
                    code,
                    namespaces.as_ref()?,
                )
            });
            let anchor = crate::functions::function_anchor(*node);
            let previous = original
                .and_then(|m| m.get(&(anchor, name.clone())))
                .filter(|f| {
                    (f.end_line, f.end_column)
                        == (node.end_position().row + 1, node.end_position().column / 2)
                });
            let halstead_counts = halstead
                .remove(&node.id())
                .or_else(|| previous.map(|f| f.halstead_counts.clone()))
                .unwrap_or_else(|| count_halstead(*node, &FxHashSet::default(), code).0);
            let dep_degree = dep_degrees
                .get(&node.id())
                .copied()
                .or_else(|| previous.map(|f| f.dep_degree))
                .unwrap_or_else(|| {
                    measure_dep_degrees(root, &[*node], code, &sets.function_nodes)[&node.id()]
                });
            FunctionMetrics {
                tokens: if include_tokens {
                    function_tokens(*node, code)
                } else {
                    Vec::new()
                },
                anchor,
                alternate_anchors: Vec::new(),
                name,
                container_name,
                node_type: node.kind_name().to_string(),
                start_line: node.start_position().row + 1,
                // The tree is parsed from UTF-16, so columns are UTF-16 code units x 2 — halving
                // yields the JavaScript string (UTF-16 code unit) column.
                start_column: node.start_position().column / 2,
                end_line: node.end_position().row + 1,
                end_column: node.end_position().column / 2,
                cyclomatic_complexity: body_metrics.cyclomatic_complexity,
                // Sonar's written spec adds +1 cognitive complexity per function in a recursion
                // cycle, but this is intentionally not implemented (issue #22): mainstream
                // implementations (PMD, SonarQube analyzers) omit it.
                cognitive_complexity: body_metrics.cognitive_complexity,
                cognitive_blocks: body_metrics.cognitive_blocks.clone(),
                nesting_depth: body_metrics.nesting_depth,
                ncss: body_metrics.ncss,
                parameter_count: count_parameters(*node, code),
                halstead_counts,
                dep_degree,
            }
        })
        .collect();

    let global_statements = module_statements(root, language);
    let initializers = count_initializer_blocks(&candidates);
    let cyclomatic_complexity = function_metrics
        .iter()
        .map(|function| function.cyclomatic_complexity)
        .sum::<u64>()
        + body_metrics.top_level_decisions
        + u64::from(global_statements > 0)
        + initializers;
    (
        Configuration {
            global_statements,
            functions: function_metrics,
            cyclomatic_complexity,
            cognitive_complexity: body_metrics.cognitive_complexity,
            nesting_depth: body_metrics.nesting_depth,
            ncss: body_metrics.ncss,
            recording: body_metrics.recording.take(),
        },
        file_counts,
    )
}

/// The body of a function, or the expression body of a C# property or indexer.
pub(crate) fn function_body(node: Node<'_>) -> Option<Node<'_>> {
    node.child_by_field_name("body")
        .or_else(|| {
            node.child_by_field_name("value")
                .filter(|n| n.kind() == "arrow_expression_clause")
        })
        .or_else(|| crate::functions::function_try_block(node))
}

/// Initializer blocks run code of their own, so each is a component like a function: Java static
/// and instance initializers, Kotlin `init` blocks, and JavaScript/TypeScript class `static`
/// blocks. Their decisions already count as decisions outside functions.
static INITIALIZER_KINDS: KindSet = KindSet::new(&[
    "static_initializer",
    "anonymous_initializer",
    "class_static_block",
    "block",
]);

/// A block of a class that runs when the class or an instance is initialized.
pub fn is_initializer_block(node: Node<'_>) -> bool {
    INITIALIZER_KINDS.contains(node)
        // A bare block is an initializer only as a direct member of a Java class or enum body.
        && (node.kind_name() != "block"
            || node.parent_node().is_some_and(|parent| {
                matches!(parent.kind_name(), "class_body" | "enum_body_declarations")
            }))
}

fn physical_body_metrics(
    root: Node<'_>,
    code: &Source<'_>,
    sets: &LanguageSets,
    scan: Option<&crate::complexity::Scan<'_>>,
) -> crate::complexity::BodyMetrics {
    let mut metrics = measure_function_body_metrics(root, sets, code, scan);
    if code.csharp_arms.is_none() {
        return metrics;
    }
    visit_named_nodes(root, |leaf| {
        if leaf.kind_name() != "preproc_inactive" {
            return;
        }
        let mut extra = 0;
        code.visit_inactive_syntax(leaf, |node, clip| {
            let shared_body = sets.function_nodes.contains(node)
                && node
                    .child_by_field_name("body")
                    .is_some_and(|body| code.utf8_offset(body.start_byte()) >= clip.end);
            if !shared_body {
                extra += crate::ncss::ncss_contribution(
                    node,
                    node.parent_node(),
                    &sets.ncss_nodes,
                    &sets.ncss_containers,
                    &sets.ncss_bare_body_parents,
                );
            }
            true
        });
        metrics.ncss += extra;
        let mut parent = leaf.parent_node();
        while let Some(node) = parent {
            if let Some(entry) = metrics.by_function.get_mut(&node.id()) {
                entry.ncss += extra;
            }
            parent = node.parent_node();
        }
    });
    metrics
}

fn count_initializer_blocks(candidates: &[Node<'_>]) -> u64 {
    candidates
        .iter()
        .filter(|node| is_initializer_block(**node))
        .count() as u64
}

/// Whether a C# or Kotlin file runs top-level code: C# top-level statements, or a Kotlin script's
/// statements beside its declarations.
fn module_statements(root: Node<'_>, language: &LanguageDefinition) -> usize {
    const KOTLIN_DECLARATIONS: &[&str] = &[
        "package_header",
        "import",
        "class_declaration",
        "object_declaration",
        "function_declaration",
        "property_declaration",
        "type_alias",
        "shebang",
        "file_annotation",
    ];
    match language.name {
        "csharp" => named_children(root)
            .iter()
            .filter(|n| n.kind_name() == "global_statement")
            .count(),
        "kotlin" if !root.has_error() => usize::from(
            named_children(root).iter().any(|child| {
                !KOTLIN_DECLARATIONS.contains(&child.kind_name())
                    && !crate::ncss::COMMENT_NODE_TYPES.contains(&child.kind_name())
            }) || language.executes_top_level,
        ),
        _ => usize::from(language.executes_top_level),
    }
}

/// Collects one file's cross-file clone-detection contribution; see CrossFileFileData.
pub fn collect_cross_file_data(
    code: &str,
    language: &LanguageDefinition,
    min_tokens: usize,
) -> Result<CrossFileFileData, String> {
    let code = normalize_line_endings(code, language.name);
    let (tree, source) = parse_source(&code, language)?;
    let _index = TreeIndex::new(&tree, language)?;
    let root = tree.root_node();
    let (_, code_line_numbers) = visit_nodes_and_classify_lines(&source, root, |_| {});
    let tokens = tokenize(root, &source);
    Ok(to_cross_file_data(&tokens, &code_line_numbers, min_tokens))
}

fn to_cross_file_data(
    tokenized: &TokenizedSource<'_>,
    code_line_numbers: &FxHashSet<usize>,
    min_tokens: usize,
) -> CrossFileFileData {
    let (candidates, tokens, container_statements, near_miss_blocks) =
        collect_cross_file_file_data(tokenized, min_tokens);
    let mut code_line_numbers: Vec<usize> = code_line_numbers.iter().copied().collect();
    code_line_numbers.sort_unstable();
    CrossFileFileData {
        candidates,
        tokens,
        container_statements,
        near_miss_blocks,
        code_line_numbers,
    }
}

/// Normalized token hash sequences of every function, index-parallel to the functions array of
/// measure().
pub fn collect_function_token_sequences(
    code: &str,
    language: &LanguageDefinition,
) -> Result<Vec<Vec<i32>>, String> {
    let code = normalize_line_endings(code, language.name);
    if crate::preprocessor::has_directive_marker(&code, language.name) {
        let (mut configured, source) =
            measure_projection(&code, language, None, true, None, |_, _, _| {})?;
        if let Some(directives) = crate::preprocessor::read(&source, language.name)? {
            let plan = crate::conditional::Plan::new(&directives, &source, language)?;
            apply_configurations(
                &mut configured.functions,
                &source,
                language,
                true,
                &plan,
                None,
            )?;
        }
        return Ok(configured.functions.into_iter().map(|f| f.tokens).collect());
    }
    let (tree, source) = parse_source(&code, language)?;
    let _index = TreeIndex::new(&tree, language)?;
    let root = tree.root_node();
    let sets = LanguageSets::of(language);
    let mut sequences = Vec::new();
    visit_named_nodes(root, |node| {
        if sets.function_nodes.contains(node)
            && !is_lambda_body_block(node)
            && is_implemented_function(node)
        {
            sequences.push(function_tokens(node, &source));
        }
    });
    Ok(sequences)
}

fn function_tokens(node: Node<'_>, source: &Source<'_>) -> Vec<i32> {
    let mut symbols = Vec::new();
    collect_token_symbols(node, source, &mut symbols, &mut FxHashMap::default());
    symbols
}

fn collect_token_symbols(
    node: Node<'_>,
    code: &Source<'_>,
    symbols: &mut Vec<i32>,
    id_index_by_name: &mut FxHashMap<String, usize>,
) {
    if crate::tokenize::is_ignored_token(node) {
        return;
    }
    if is_atomic_operand(node) {
        symbols.push(hash_text(node.kind_name()));
        return;
    }
    if !is_token(node) {
        for child in all_children(node) {
            collect_token_symbols(child, code, symbols, id_index_by_name);
        }
        return;
    }
    if crate::tokenize::is_aliased_undefined(node)
        || crate::util::is_verbatim_identifier(node, code)
    {
        symbols.push(hash_text(node_text(node, code)));
        return;
    }
    if crate::tokenize::ANONYMIZED_IDENTIFIER_TYPES.contains(&node.kind_name())
        || matches!(
            node.kind_name(),
            "property_identifier" | "field_identifier" | "type_identifier"
        )
    {
        let next_index = id_index_by_name.len();
        let index = *id_index_by_name
            .entry(node_text(node, code).to_string())
            .or_insert(next_index);
        symbols.push(hash_text(&format!("id{index}")));
        return;
    }
    // Remaining operand leaves are literals, normalized by kind; everything else (keywords,
    // operators, punctuation) is kept verbatim.
    symbols.push(hash_text(if OPERAND_KINDS.contains(node) {
        node.kind_name()
    } else {
        node_text(node, code)
    }));
}

/// Parses the source from UTF-16, matching node-tree-sitter's JavaScript string semantics:
/// tree-sitter's error recovery differs between input encodings for malformed non-ASCII source.
pub(crate) fn parse_source<'a>(
    code: &'a str,
    language: &LanguageDefinition,
) -> Result<(tree_sitter::Tree, Source<'a>), String> {
    const MAX_RETAINED_UTF16: usize = 4 * 1024 * 1024;
    thread_local! {
        static PARSER: std::cell::RefCell<(tree_sitter::Parser, Option<usize>)> =
            std::cell::RefCell::new((tree_sitter::Parser::new(), None));
        static UTF16: std::cell::RefCell<Vec<u16>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    UTF16.with_borrow_mut(|utf16| {
        utf16.clear();
        utf16.reserve(code.len());
        utf16.extend(code.encode_utf16());
        let result = PARSER.with_borrow_mut(|(parser, grammar_index)| {
            if *grammar_index != Some(language.grammar_index()) {
                *grammar_index = None;
                parser
                    .set_language(&language.grammar())
                    .map_err(|error| error.to_string())?;
                *grammar_index = Some(language.grammar_index());
            }
            parse_metric_input(parser, code, utf16, language)
        });
        utf16.clear();
        if utf16.capacity() > MAX_RETAINED_UTF16 {
            *utf16 = Vec::new();
        }
        result
    })
}

fn parse_metric_input<'a>(
    parser: &mut tree_sitter::Parser,
    code: &'a str,
    utf16: &[u16],
    language: &LanguageDefinition,
) -> Result<(tree_sitter::Tree, Source<'a>), String> {
    let parse = |parser: &mut tree_sitter::Parser| {
        parser.parse_utf16_le(utf16).ok_or_else(|| {
            parser.reset();
            "parse failed".to_string()
        })
    };
    let tree = parse(parser)?;
    let root = tree.root_node();
    let csharp_branches = language.name == "csharp"
        && code.contains('#')
        && code
            .lines()
            .any(|line| matches!(crate::util::csharp_conditional(line), Some("if")));
    let c_adjustments = matches!(language.name, "c" | "cpp")
        && (code.contains("\\\n")
            || code.contains("\\\r")
            || (language.name == "cpp"
                && root.has_error()
                && (crate::preprocessor::has_directive_marker(code, language.name)
                    || code.contains("if"))));
    if !c_adjustments && !csharp_branches {
        return Ok((tree, Source::plain(code)));
    }
    let index = TreeIndex::new(&tree, language)?;
    let mut source = Source::new(code, language.name, root);
    if csharp_branches {
        source.csharp_arms = Some(Default::default());
        let groups = source.csharp_groups(root);
        drop(index);
        let tree = crate::csharp::join_groups(parser, utf16, &source, tree, groups, Vec::new())?;
        return Ok((tree, source));
    }
    let ranges = source.parsing_ranges(language.name, root);
    drop(index);
    if ranges.is_empty() {
        return Ok((tree, source));
    }
    Ok((parse_ranges(parser, utf16, &ranges)?, source))
}

pub(crate) fn parse_ranges(
    parser: &mut tree_sitter::Parser,
    utf16: &[u16],
    ranges: &[tree_sitter::Range],
) -> Result<tree_sitter::Tree, String> {
    parser
        .set_included_ranges(ranges)
        .map_err(|error| error.to_string())?;
    let parsed = parser.parse_utf16_le(utf16);
    parser
        .set_included_ranges(&[])
        .expect("empty included ranges cover the whole input");
    parsed.ok_or_else(|| {
        parser.reset();
        "parse failed".into()
    })
}

struct CommentSpan {
    start_column: usize,
    end_column: usize,
}

/// Line metrics plus the 1-based numbers of lines that are neither blank nor comment-only, shared
/// by the line counts and duplication line coverage so the coverage and its code-line denominator
/// agree.
fn visit_nodes_and_classify_lines<'t>(
    code: &Source<'_>,
    root: Node<'t>,
    mut visit: impl FnMut(Node<'t>),
) -> (LineMetrics, FxHashSet<usize>) {
    let mut comment_spans_by_line = FxHashMap::default();
    visit_named_nodes(root, |node| {
        visit(node);
        if node.kind_name() == "preproc_inactive" && crate::tree_index::language_name() == "csharp"
        {
            record_inactive_comments(node, code, &mut comment_spans_by_line);
        } else {
            record_comment_spans(node, 0, &mut comment_spans_by_line);
        }
    });
    let source_lines = split_lines(code.code);
    if !code.header_comments.is_empty() {
        record_header_comments(code, &source_lines, &mut comment_spans_by_line);
    }
    let mut blank = 0;
    let mut comment = 0;
    let mut code_line_numbers = FxHashSet::default();

    for (index, line) in source_lines.iter().enumerate() {
        if line.chars().all(is_js_whitespace) {
            blank += 1;
            continue;
        }
        let relevant_spans = comment_spans_by_line
            .get(&index)
            .map(Vec::as_slice)
            .unwrap_or_default();
        if is_comment_only_line(line, relevant_spans) {
            comment += 1;
        } else {
            code_line_numbers.insert(index + 1);
        }
    }

    (
        LineMetrics {
            total: source_lines.len(),
            code: code_line_numbers.len(),
            comment,
            blank,
        },
        code_line_numbers,
    )
}

fn record_header_comments(
    code: &Source<'_>,
    lines: &[&str],
    by_line: &mut FxHashMap<usize, Vec<CommentSpan>>,
) {
    let mut comments = code.header_comments.as_slice();
    for (row, line) in lines.iter().enumerate() {
        let start = line.as_ptr() as usize - code.code.as_ptr() as usize;
        let end = start + line.len();
        comments = &comments[comments.partition_point(|span| span.end <= start)..];
        for span in comments.iter().take_while(|span| span.start < end) {
            by_line.entry(row).or_default().push(CommentSpan {
                start_column: line[..span.start.saturating_sub(start)]
                    .encode_utf16()
                    .count(),
                end_column: line[..span.end.min(end) - start].encode_utf16().count(),
            });
        }
    }
}

fn record_inactive_comments(
    node: Node<'_>,
    source: &Source<'_>,
    by_line: &mut FxHashMap<usize, Vec<CommentSpan>>,
) {
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&crate::languages::find_language("csharp").unwrap().grammar())
        .unwrap();
    let mut units = Vec::new();
    for line in node_text(node, source).split_inclusive('\n') {
        if crate::util::csharp_conditional(line).is_some() {
            units.extend(
                line.encode_utf16()
                    .map(|unit| if unit == 10 { 10 } else { 32 }),
            );
        } else {
            units.extend(line.encode_utf16());
        }
    }
    if let Some(tree) = parser.parse_utf16_le(&units) {
        let mut nodes = vec![tree.root_node()];
        while let Some(child) = nodes.pop() {
            record_comment_spans(child, node.start_position().row, by_line);
            nodes.extend(child.named_children(&mut child.walk()));
        }
    }
}

fn record_comment_spans(
    node: Node<'_>,
    row_offset: usize,
    by_line: &mut FxHashMap<usize, Vec<CommentSpan>>,
) {
    if matches!(node.kind(), "comment" | "line_comment" | "block_comment") {
        for row in node.start_position().row..=node.end_position().row {
            by_line
                .entry(row + row_offset)
                .or_default()
                .push(comment_span_for_row(node, row));
        }
    }
}

fn comment_span_for_row(node: Node<'_>, row: usize) -> CommentSpan {
    // Node columns are UTF-16 code units x 2 (the tree is parsed from UTF-16);
    // halving matches the code-unit columns the line scan below counts.
    CommentSpan {
        start_column: if row == node.start_position().row {
            node.start_position().column / 2
        } else {
            0
        },
        end_column: if row == node.end_position().row {
            node.end_position().column / 2
        } else {
            usize::MAX
        },
    }
}

fn is_comment_only_line(line: &str, relevant_spans: &[CommentSpan]) -> bool {
    if relevant_spans.is_empty() {
        return false;
    }

    // A line may hold several comments (`/* one */ /* two */`), so every non-whitespace column must
    // be covered by the UNION of spans, not by a single span. Columns are UTF-16 code units,
    // matching the span columns derived from the UTF-16 parse.
    let mut column = 0;
    for character in line.chars() {
        if !is_js_whitespace(character)
            && !relevant_spans
                .iter()
                .any(|span| span.start_column <= column && column < span.end_column)
        {
            return false;
        }
        column += character.len_utf16();
    }
    true
}
