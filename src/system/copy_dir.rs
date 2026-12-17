use crate::{
    FileSystem, environment as e,
    error::{Error, Message},
    state::FileKind,
    system::SystemInput,
    template::{Template, jinja},
    unit::{CopyTemplate, SystemUnit},
};
use because::Context as _;
use serde::{Deserialize, Deserializer, de};
use std::fmt;
use terrarium::Kind;

/// How a copy-dir treats the files it copies.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Templates {
    /// Copied as they are.
    #[default]
    None,
    /// Rendered as handlebars templates, with a `quickcfg:` header.
    Handlebars,
    /// Rendered as jinja templates.
    Jinja,
}

impl<'de> Deserialize<'de> for Templates {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Bool(bool),
            Name(String),
        }

        match Raw::deserialize(deserializer)? {
            Raw::Bool(false) => Ok(Templates::None),
            Raw::Bool(true) => Ok(Templates::Handlebars),
            Raw::Name(name) => match name.as_str() {
                "handlebars" => Ok(Templates::Handlebars),
                "jinja" => Ok(Templates::Jinja),
                _ => Err(de::Error::custom(format!(
                    "expected `true`, `false`, `handlebars` or `jinja`, but found `{name}`"
                ))),
            },
        }
    }
}

system_struct! {
    #[doc = "Builds one unit for every directory and file that needs to be copied."]
    CopyDir {
        #[doc="Where to copy from."]
        pub from: Template,
        #[doc="Where to copy to."]
        pub to: Template,
        #[serde(default)]
        #[doc="If and how files are treated as templates."]
        pub templates: Templates,
    }
}

impl CopyDir {
    system_defaults!(translate);

    /// Copy one directory to another.
    pub fn apply<E>(&self, input: SystemInput<E>) -> Result<Vec<SystemUnit>, Error>
    where
        E: Copy + e::Environment,
    {
        let SystemInput {
            root,
            dirs,
            facts,
            data,
            environment,
            file_system,
            ..
        } = input;

        let mut units = Vec::new();

        let from = match self
            .from
            .as_path(root, dirs, facts, environment)
            .with_context(|| Message::Resolving(self.from.to_string()))?
        {
            Some(from) => from,
            None => return Ok(units),
        };

        // resolve destination, if unspecified defaults to relative current directory.
        let to = match self
            .to
            .as_path(root, dirs, facts, environment)
            .with_context(|| Message::Resolving(self.to.to_string()))?
        {
            Some(to) => to,
            None => return Ok(units),
        };

        for e in ignore::WalkBuilder::new(&from).hidden(false).build() {
            let e = e.with_context(|| Message::Walking(from.clone()))?;
            let from_path = e.path();
            let to_path =
                to.join(
                    from_path
                        .strip_prefix(&from)
                        .with_context(|| Message::Relativizing {
                            path: from_path.to_owned(),
                            base: from.clone(),
                        })?,
                );

            let from = file_system
                .fs()
                .symlink_metadata(from_path)
                .with_context(|| Message::ReadingMetadata(from_path.to_owned()))?;
            let to = file_system.try_open_meta(&to_path)?;

            let source_type = from.kind();

            if source_type == Kind::Symlink {
                let link = file_system
                    .fs()
                    .read_link(from_path)
                    .with_context(|| Message::ReadingLink(from_path.to_owned()))?;

                match file_system.symlink(from_path, &to_path, link, to.as_ref())? {
                    Some(unit) => units.push(unit),
                    None => input.record_unchanged(&to_path, FileKind::Symlink, Some(from_path))?,
                }

                continue;
            }

            if source_type == Kind::Dir {
                if FileSystem::should_create_dir(&to_path, to.as_ref())? {
                    units.extend(file_system.create_dir_all(&to_path)?);
                } else {
                    input.record_unchanged(&to_path, FileKind::Directory, None)?;
                }

                continue;
            }

            if source_type == Kind::File {
                let unit = match self.templates {
                    Templates::None => {
                        file_system.copy_file(from_path, &from, &to_path, to.as_ref(), false)?
                    }
                    Templates::Handlebars => {
                        // Checked even when it would not be rendered, so a broken
                        // template fails the plan.
                        CopyTemplate::check(file_system.fs(), from_path, data)?;
                        file_system.copy_file(from_path, &from, &to_path, to.as_ref(), true)?
                    }
                    Templates::Jinja => {
                        let source = file_system
                            .fs()
                            .read_to_string(from_path)
                            .with_context(|| Message::Reading(from_path.to_owned()))?;
                        let name = from_path.display().to_string();
                        let content = jinja::render(&name, &source, data, environment)
                            .with_context(|| Message::RenderingTemplate(from_path.to_owned()))?;
                        file_system.write_template(
                            from_path,
                            &from,
                            &to_path,
                            to.as_ref(),
                            content.into_bytes(),
                        )?
                    }
                };

                match unit {
                    Some(unit) => units.push(unit),
                    None => input.record_unchanged(&to_path, FileKind::File, Some(from_path))?,
                }

                continue;
            }

            return Err(Message::UnsupportedFileType(from_path.to_owned()).into());
        }

        Ok(units)
    }
}

impl fmt::Display for CopyDir {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(fmt, "copy directory from `{}` to `{}`", self.from, self.to)
    }
}
