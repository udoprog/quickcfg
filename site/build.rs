fn main() -> Result<(), trug_include::Error> {
    // manual.rs, rendered from ../manual by the trug-manual module.
    trug_include::include("manual.rs", b"")?;
    Ok(())
}
