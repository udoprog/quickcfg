use super::*;

/// Copy `one` to `out1` and `two` to `out2`, with what is given in place of
/// the `id` and `requires` of each.
fn copies(one: &str, two: &str) -> String {
    format!(
        "[[systems]]\ntype = \"copy-dir\"\n{one}\nfrom = \"one\"\nto = \"out1\"\n\n\
         [[systems]]\ntype = \"copy-dir\"\n{two}\nfrom = \"two\"\nto = \"out2\"\n"
    )
}

fn setup() -> Fixture {
    let t = Fixture::new();
    t.write(t.root().join(native("one/x")), "x");
    t.write(t.root().join(native("two/y")), "y");
    t
}

fn error(t: &Fixture, systems: &str) -> String {
    let planned = t.try_plan(&["--plan"], systems, Data::new(None, []));
    planned.err().unwrap()
}

#[test]
fn circles_are_errors() {
    let t = setup();
    let circle = copies(
        "id = \"a\"\nrequires = [\"b\"]",
        "id = \"b\"\nrequires = [\"a\"]",
    );

    let changed = error(&t, &circle);
    assert!(changed.contains("circle"), "{changed}");
    assert!(changed.contains("a -> b -> a"), "{changed}");

    // Systems which are up to date have no units, so what requires them waits
    // for what they require instead.
    t.run(&copies("id = \"a\"", "id = \"b\""), Data::new(None, []));
    assert_eq!(error(&t, &circle), changed);
}

#[test]
fn requiring_itself_is_an_error() {
    let error = error(&setup(), &copies("id = \"a\"\nrequires = [\"a\"]", ""));
    assert!(error.contains("a -> a"), "{error}");
}

#[test]
fn shared_ids_are_errors() {
    let error = error(&setup(), &copies("id = \"a\"", "id = \"a\""));
    assert!(error.contains("the id `a`"), "{error}");
    assert!(error.contains("`one` to `out1`"), "{error}");
    assert!(error.contains("`two` to `out2`"), "{error}");
}

#[test]
fn unknown_ids_are_ignored() {
    let t = setup();
    let p = t.plan(&["--plan"], &copies("requires = [\"missing\"]", ""));
    assert!(p.plan.schedule.unscheduled.is_empty());
}
