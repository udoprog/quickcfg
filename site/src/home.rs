use wasm_bindgen_futures::{JsFuture, spawn_local};
use yew::prelude::*;

use sockel::{
    Button, ButtonVariant, Card, CardGrid, Cluster, CodeSnippet, Gap, GridSize, SectionHead, Stack,
};

use crate::{GITHUB, class};

const INSTALL: &str = "curl -fsSL https://udoprog.github.io/quickcfg/install.sh | sh";
const FROM_SOURCE: &str = "cargo install quickcfg";
const INIT: &str = "qc --init <git-url>";

/// The strengths, as the crate docs give them.
const STRENGTHS: &[(&str, &str)] = &[
    (
        "See it before it happens",
        "qc --plan shows every path it would create, update or link, with content diffs and the order it runs things in, without changing anything.",
    ),
    (
        "Fast",
        "Everything is planned up front into a dependency graph and run in parallel stages, and only what has changed is touched.",
    ),
    (
        "Small configuration",
        "A few powerful systems, like copy-dir with templates, do a lot of work with very little configuration.",
    ),
    (
        "One repository for every machine",
        "Values are layered per distribution or operating system, with secrets kept out of git.",
    ),
    (
        "Keeps itself up to date",
        "It pulls changes to your configuration before applying it, so what you push from one machine reaches the others.",
    ),
    ("A single binary", "Nothing to install beside qc itself."),
];

const EXAMPLE: &str = "hierarchy:
  - secrets.yml
  - db/{distro}.yml
  - db/common.yml

systems:
  - type: copy-dir
    from: home
    to: home://
    templates: true
  - type: install";

/// `qc --plan` against the example, as the crate docs show it.
const PLAN: &str = "$ qc --plan
system #0 install packages using primary provider
  * run         fedora: install packages (installed set not checked): git, neovim, zsh
system #1 copy directory from `home` to `home://`
  ~ update      /home/john/.gitconfig (76 -> 77 bytes)
      │ @@ -2,4 +2,4 @@
      │  [user]
      │      name = John Doe
      │  [core]
      │ -    editor = vim
      │ +    editor = nvim
  + create      /home/john/.config/nvim
  + create      /home/john/.config/nvim/init.vim (11 bytes, mode 644)
      │ @@ -0,0 +1 @@
      │ +set number
...
summary: 4 unit(s) in 3 stage(s); 2 create, 1 update";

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
                    <h1 class={class::HERO_TITLE}>{ "Your machines, configured. Quickly." }</h1>
                    <p class={class::LEAD}>
                        { "quickcfg reads a declarative configuration from your dotfiles repository \
                           and brings the machine it runs on in line with it: files copied, linked \
                           and filled in from templates, packages installed, repositories cloned \
                           and kept up to date. Run it on every machine you use, and they all end \
                           up the same, with the differences you asked for." }
                    </p>
                    <Cluster>
                        <Button variant={ButtonVariant::Primary} href="#/manual/">{ "Read the manual" }</Button>
                        <Button href="#install">{ "Install" }</Button>
                        <Button variant={ButtonVariant::Ghost} href={GITHUB}>{ "GitHub" }</Button>
                    </Cluster>
                </Stack>
            </section>

            <section class={class::SECTION}>
                <img class={class::SHOWCASE} src="gfx/example1.gif"
                    alt="qc applying a configuration in a terminal" />
            </section>

            <section class={class::SECTION}>
                <Stack gap={Gap::Loose}>
                    <SectionHead title={html! { "Why quickcfg" }} />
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
                        { "On Linux and macOS, install the latest release of " }<code>{ "qc" }</code>
                        { " into " }<code>{ "~/.local/bin" }</code>{ ":" }
                    </p>
                    <Command text={INSTALL} />
                    <p class={class::MUTED}>
                        { "Set " }<code>{ "QUICKCFG_INSTALL_DIR" }</code>{ " to install elsewhere, or " }
                        <code>{ "QUICKCFG_VERSION" }</code>
                        { " to a release tag to pin one. On Windows, download the zip from the " }
                        <a href={format!("{GITHUB}/releases")}>{ "releases" }</a>
                        { " or build it with cargo:" }
                    </p>
                    <Command text={FROM_SOURCE} />
                </Stack>
            </section>

            <section class={class::SECTION}>
                <Stack gap={Gap::Loose} flush=true>
                    <SectionHead title={html! { "One file describes it all" }} />
                    <p>
                        { "A " }<code>{ "quickcfg.yml" }</code>
                        { " at the root of your configuration repository describes what to apply. \
                           This one copies " }<code>{ "home/" }</code>
                        { " into your home directory, filling in templates from the data files \
                           listed under " }<code>{ "hierarchy" }</code>
                        { ", and installs the packages they list:" }
                    </p>
                    <CodeSnippet code={EXAMPLE} class={classes!(class::TERMINAL, class::COMMAND)} />
                    <p>{ "Clone it onto a machine:" }</p>
                    <Command text={INIT} />
                    <p>
                        { "Then see exactly what it would do, with content diffs, before \
                           anything changes, and apply it with " }<code>{ "qc" }</code>{ ":" }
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
