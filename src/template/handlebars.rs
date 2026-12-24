//! Handlebars templates, which name the hierarchy keys they use in a
//! `quickcfg:` header.

use crate::error::{Message, Result};
use crate::hierarchy::Data;
use because::Context as _;
use handlebars::{Context, Handlebars, Output, RenderContext, Renderable, Template};
use std::io;
use std::path::Path;

/// Render the handlebars template `source`, which was read from `from`.
pub(crate) fn render(from: &Path, source: &str, data: &Data) -> Result<Vec<u8>> {
    let data = data
        .load_from_spec(source)
        .with_context(|| Message::LoadingHierarchy(from.to_owned()))?;

    let rendering = || Message::RenderingTemplate(from.to_owned());

    let mut template = Template::compile(source).with_context(rendering)?;
    template.name = Some(from.display().to_string());

    let context = Context::wraps(data).with_context(rendering)?;
    let mut out = Bytes(Vec::new());

    template
        .render(
            &Handlebars::new(),
            &context,
            &mut RenderContext::new(None),
            &mut out,
        )
        .with_context(rendering)?;

    Ok(out.0)
}

struct Bytes(Vec<u8>);

impl Output for Bytes {
    fn write(&mut self, seg: &str) -> io::Result<()> {
        self.0.extend_from_slice(seg.as_bytes());
        Ok(())
    }
}
