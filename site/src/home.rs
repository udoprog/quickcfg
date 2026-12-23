use std::rc::Rc;

use wasm_bindgen_futures::{JsFuture, spawn_local};
use yew::prelude::*;

use sockel::{
    Button, ButtonVariant, Card, CardGrid, Cast, CastPlayer, Cluster, CodeSnippet, Gap, GridSize,
    SectionHead, Stack,
};

use crate::{GITHUB, class, github_logo};

const INSTALL: &str = "curl -fsSL https://udoprog.github.io/quickcfg/install.sh | sh";
const FROM_SOURCE: &str = "cargo install quickcfg";
const INIT: &str = "qc --init <git-url>";

/// The strengths, as the crate docs give them.
const STRENGTHS: &[(&str, &str)] = &[
    (
        "Preview changes first",
        "qc --plan shows every path it would create, update or link, with content diffs and execution order, without changing anything.",
    ),
    (
        "Parallel and incremental",
        "Work is planned into a dependency graph and run in parallel stages. Files and packages that are already up to date are skipped.",
    ),
    (
        "Concise configuration",
        "A single rule, such as copying a directory with templates enabled, can manage an entire home directory instead of listing files one by one.",
    ),
    (
        "One repository for every machine",
        "Share one setup across Linux, macOS and Windows. Per-machine values live in layered TOML files, and secrets can stay in a git-ignored file.",
    ),
    (
        "Pulls configuration updates",
        "Before applying, qc checks your configuration repository for new commits and pulls them, so changes pushed from one machine reach the others.",
    ),
    (
        "Single binary",
        "Compiled into one executable (qc) with no runtime dependencies to install.",
    ),
];

const EXAMPLE: &str = r#"hierarchy = [
    "secrets.toml",
    "db/{distro}.toml",
    "db/common.toml",
]

[[systems]]
type = "copy-dir"
from = "home"
to = "qc://home"
templates = true

[[systems]]
type = "install""#;

/// `qc --plan` against the example, as the crate docs show it.
const PLAN: &str = "$ qc --plan
system #0 copy directory from `home` to `qc://home`
  ~ update      /home/john/.gitconfig (76 -> 77 bytes)
/home/john/.gitconfig
   1   [user]
   2       name = John Doe
   3   [core]
   4 -     editor = vim
   4 +     editor = nvim
  + create      /home/john/.config/nvim
  + create      /home/john/.config/nvim/init.vim (11 bytes, mode 644)
/home/john/.config/nvim/init.vim · new file
   1 + set number
system #1 install packages using primary provider
  * run         fedora: install packages (installed set not checked): git, neovim, zsh
...
summary: 4 unit(s) in 3 stage(s); 2 create, 1 update";

/// A scripted session of `qc --plan` and `qc` on a new machine.
const DEMO: &str = include_str!("qc.cast");

#[function_component]
fn Demo() -> Html {
    let cast = use_memo((), |()| Cast::parse(DEMO).map(Rc::new));

    match &*cast {
        Ok(cast) => html! {
            <CastPlayer {cast} autoplay=true looped=true
                label="qc previewing and applying a configuration in a terminal" />
        },
        Err(error) => html! {
            <p class={class::MUTED}>{ format!("The demo session could not be read: {error}") }</p>
        },
    }
}

#[function_component]
fn CopyButton(props: &CopyProps) -> Html {
    let label = use_state(|| "Copy");

    let onclick = {
        let label = label.clone();
        let text = props.text.clone();

        Callback::from(move |_: MouseEvent| {
            let Some(window) = web_sys::window() else {
                return;
            };

            let promise = window.navigator().clipboard().write_text(&text);
            let label = label.clone();

            spawn_local(async move {
                match JsFuture::from(promise).await {
                    Ok(_) => label.set("Copied"),
                    Err(_) => label.set("Press Ctrl+C"),
                }
            });
        })
    };

    html! {
        <Button {onclick}>{ *label }</Button>
    }
}

#[derive(Properties, PartialEq)]
struct CopyProps {
    text: AttrValue,
}

#[function_component]
fn Command(props: &CopyProps) -> Html {
    html! {
        <Cluster nowrap=true class={class::COMMAND}>
            <CodeSnippet code={props.text.clone()} class={classes!(class::TERMINAL, sockel::class::GROW)} />
            <CopyButton text={props.text.clone()} />
        </Cluster>
    }
}

#[function_component]
pub fn Home() -> Html {
    html! {
        <main class={class::HOME}>
            <section class={class::HERO}>
                <Stack gap={Gap::Loose}>
                    <h1 class={class::HERO_TITLE}>{ "Configure your machines from one git repository" }</h1>
                    <p class={class::LEAD}>
                        { "Setting up a new machine or keeping dotfiles in sync across several \
                           gets repetitive. quickcfg (qc) reads a TOML configuration from your \
                           git repository and brings the machine in line with it: copying and \
                           linking files, filling in templates, installing packages and cloning \
                           repositories. Run it on every machine you use to keep them consistent, \
                           with per-machine overrides where they differ." }
                    </p>
                    <Cluster>
                        <Button variant={ButtonVariant::Primary} href="#/manual/">{ "Read the manual" }</Button>
                        <Button href="#install">{ "Install" }</Button>
                        <Button variant={ButtonVariant::Ghost} href={GITHUB} icon={github_logo()}>{ "GitHub" }</Button>
                    </Cluster>
                </Stack>
            </section>

            <section class={class::SECTION}>
                <Demo />
            </section>

            <section class={class::SECTION}>
                <Stack gap={Gap::Loose}>
                    <SectionHead title={html! { "What it does" }} />
                    <CardGrid size={GridSize::Wide}>
                        { for STRENGTHS.iter().map(|(title, text)| html! {
                            <Card tag="li" gap={Gap::Snug}>
                                <strong>{ *title }</strong>
                                <p class={class::MUTED}>{ *text }</p>
                            </Card>
                        }) }
                    </CardGrid>
                </Stack>
            </section>

            <section class={class::SECTION} id="install">
                <Stack gap={Gap::Loose} flush=true>
                    <SectionHead title={html! { "Install" }} />
                    <p>
                        { "On x86_64 Linux and Apple silicon macOS, install the latest prebuilt " }
                        <code>{ "qc" }</code>
                        { " into " }<code>{ "~/.local/bin" }</code>{ ":" }
                    </p>
                    <Command text={INSTALL} />
                    <p class={class::MUTED}>
                        { "Set " }<code>{ "QUICKCFG_INSTALL_DIR" }</code>{ " to install elsewhere, or " }
                        <code>{ "QUICKCFG_VERSION" }</code>
                        { " to a release tag to pin a version. On Windows, download the zip from the " }
                        <a href={format!("{GITHUB}/releases")}>{ "releases page" }</a>
                        { ". On any platform with a Rust toolchain, you can also build from source with cargo:" }
                    </p>
                    <Command text={FROM_SOURCE} />
                </Stack>
            </section>

            <section class={class::SECTION}>
                <Stack gap={Gap::Loose} flush=true>
                    <SectionHead title={html! { "How a configuration looks" }} />
                    <p>
                        { "A " }<code>{ "quickcfg.toml" }</code>
                        { " file at the root of your repository lists two things: " }
                        <code>{ "hierarchy" }</code>
                        { " (the TOML data files to read, most specific first) and " }
                        <code>{ "systems" }</code>
                        { " (the steps to apply). This example copies " }<code>{ "home/" }</code>
                        { " into your home directory (" }<code>{ "qc://home" }</code>
                        { "), fills in templates from those data files, and installs the packages they list:" }
                    </p>
                    <CodeSnippet code={EXAMPLE} class={classes!(class::TERMINAL, class::COMMAND)} />
                    <p>{ "Clone and apply your repository on a new machine:" }</p>
                    <Command text={INIT} />
                    <p>
                        { "Before applying later changes (or against a local checkout with " }
                        <code>{ "qc --root <dir> --plan" }</code>
                        { "), preview what " }<code>{ "qc" }</code>
                        { " would change with " }<code>{ "qc --plan" }</code>
                        { ", then apply it with " }<code>{ "qc" }</code>{ ":" }
                    </p>
                    <CodeSnippet code={PLAN} class={classes!(class::TERMINAL, class::COMMAND)} />
                    <p>
                        <a href="#/manual/getting-started">{ "Getting started →" }</a>
                    </p>
                </Stack>
            </section>
        </main>
    }
}
