use fanfare::testing::{Described, DescribedResult};

/// The lines of every list which was printed, each ending in a newline, and
/// then a `warning:` line for each warning.
///
/// A diff is a `diff <path>` line followed by every line it had, each after a
/// `-`, and every line it has, each after a `+`. That is not how fanfare shows
/// it, which tests should not depend on, but says what it was given in order.
pub(crate) fn printed(described: &Described) -> String {
    let mut out = String::new();

    for result in described.results() {
        match result {
            DescribedResult::List(list) => {
                for item in list.items() {
                    out.push_str(item);
                    out.push('\n');
                }
            }
            DescribedResult::Diff(diff) => {
                out.push_str("diff ");
                out.push_str(diff.path());
                out.push('\n');

                for (sign, text) in [('-', diff.old_text()), ('+', diff.new_text())] {
                    for line in text.unwrap_or_default().lines() {
                        out.push(sign);
                        out.push_str(line);
                        out.push('\n');
                    }
                }
            }
            _ => {}
        }
    }

    for warning in described.warnings() {
        out.push_str("warning: ");
        out.push_str(warning.message());
        out.push('\n');
    }

    out
}
