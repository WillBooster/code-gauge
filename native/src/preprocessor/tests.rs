use super::*;

#[test]
fn coverage_charges_solver_decisions_against_work_budget() {
    let mut code = String::new();
    for i in 0..10 {
        code.push_str(&format!(
            "#if (X == 0) && (X == {})\nint x{i};\n#endif\n",
            i + 1
        ));
    }
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_c::LANGUAGE.into())
        .unwrap();
    let tree = parser.parse(code.as_bytes()).unwrap();
    let source = Source::new(&code, "c", tree.root_node());
    let directives = read(&source, "c").unwrap().unwrap();
    let all = vec![true; directives.headers.len()];
    assert!(directives.coverage_of(&all).is_ok());

    let limited = read(&source, "c").unwrap().unwrap();
    // 20 headers incur 1 base projection (65,536) + 10 symbolic evals (10,240) = 75,776
    // non-solver work (< 200,000), so exceeding 200,000 requires charging solver decisions.
    limited.budget.set(200_000);
    assert_eq!(
        limited.coverage_of(&all).err().as_deref(),
        Some(WORK_LIMIT_ERROR)
    );
}
