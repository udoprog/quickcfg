use fanfare::testing::{Described, DescribedResult};

/// The lines of every list which was printed, each ending in a newline, and
/// then a `warning:` line for each warning.
pub(crate) fn printed(described: &Described) -> String {
    let mut out = String::new();

    for result in described.results() {
        if let DescribedResult::List(list) = result {
            for item in list.items() {
                out.push_str(item);
                out.push('\n');
            }
        }
    }

    for warning in described.warnings() {
        out.push_str("warning: ");
        out.push_str(warning.message());
        out.push('\n');
    }

    out
}
