use super::{Definition, Directive, Header};

// Adjacent guarded writes of one flag have one observable effect: any guard sets it.
pub(super) fn combine_flag_writers(code: &str, headers: Vec<Header>) -> Vec<Header> {
    let mut input = headers.into_iter();
    let mut result = Vec::new();
    while !input.as_slice().is_empty() {
        let run = flag_run(code, input.as_slice());
        if run < 2 {
            result.push(input.next().unwrap());
            continue;
        }
        let mut opener = input.next().unwrap();
        let Directive::If(condition) = &mut opener.directive else {
            unreachable!()
        };
        for _ in 1..run {
            let next = input.nth(2).unwrap();
            let Directive::If(guard) = next.directive else {
                unreachable!()
            };
            condition.push("||".into());
            condition.extend(guard);
            opener.range.end = next.range.end;
        }
        result.push(opener);
        result.extend(input.by_ref().take(2));
    }
    result
}

fn flag_run(code: &str, headers: &[Header]) -> usize {
    let mut blocks = headers.as_chunks::<3>().0.iter();
    let Some(first) = blocks.next() else { return 0 };
    let Some(flag) = guarded_flag(code, first) else {
        return 0;
    };
    let mut end = first[2].range.end;
    let mut count = 1;
    for block in blocks {
        if !code[end..block[0].range.start].trim_ascii().is_empty()
            || guarded_flag(code, block) != Some(flag)
        {
            break;
        }
        end = block[2].range.end;
        count += 1;
    }
    count
}

fn guarded_flag<'a>(code: &str, block: &'a [Header]) -> Option<&'a Definition> {
    let Directive::If(guard) = &block[0].directive else {
        return None;
    };
    let Directive::Define(flag) = &block[1].directive else {
        return None;
    };
    let guard = match guard.as_slice() {
        [negation, rest @ ..] if negation == "!" => rest,
        tokens => tokens,
    };
    let [defined, open, name, close] = guard else {
        return None;
    };
    (flag.is_flag()
        && matches!(block[2].directive, Directive::End)
        && defined == "defined"
        && open == "("
        && close == ")"
        && name.is_ascii()
        && crate::cpp::identifier(name)
        && name != &flag.name
        && block[0].raw_tokens.is_none()
        && block.windows(2).all(|w| {
            code[w[0].range.end..w[1].range.start]
                .trim_ascii()
                .is_empty()
        }))
    .then_some(flag)
}
