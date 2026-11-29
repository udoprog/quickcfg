include!("style.rs");

fn main() -> Result<(), trug_include::Error> {
    style().compile();
    // manual.json, rendered from ../manual by the trug-manual module.
    trug_include::include("manual.json", b"")?;
    Ok(())
}
