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
        "Zero dependencies",
        "All you need is the qc binary and your configuration repository.",
    ),
    (
        "Blazingly fast",
        "Multi-threaded, with a simple dependency graph deciding what can run in parallel.",
    ),
    (
        "Flexible but opinionated",
        "A few powerful primitives, like copy-dir, do a lot of work with very little configuration.",
    ),
    (
        "Only what has changed",
        "Fast checksumming skips unnecessary work, so changes are only applied when they have to be.",
    ),
];

const EXAMPLE: &str = "git_refresh: 1d

hierarchy:
  - secrets.yml
  - db/common.yml
  - db/{distro}.yml

systems:
  - type: install
  - type: copy-dir
    from: ./home
    to: home://
    templates: true";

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
                           and brings the machine it runs on in line with it: packages installed, \
                           files copied, linked and templated, repositories synced. It runs \
                           everything in parallel and only touches what has changed." }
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

            <section class={class::SECTION}>
                <Stack gap={Gap::Loose} flush=true>
                    <SectionHead title={html! { "One file describes it all" }} />
                    <p>
                        { "A " }<code>{ "quickcfg.yml" }</code>
                        { " at the root of your repository names the data hierarchy and the systems \
                           to apply. This one installs your packages and copies your home directory \
                           files into place, filling in templates from the hierarchy:" }
                    </p>
                    <CodeSnippet code={EXAMPLE} class={classes!(class::TERMINAL, class::COMMAND)} />
                    <p>
                        <a href="#/manual/configuration">{ "Configuration →" }</a>
                    </p>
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
                        { " or build it with cargo." }
                    </p>
                    <p>{ "Or build it from source with cargo:" }</p>
                    <Command text={FROM_SOURCE} />
                    <p>{ "Then point it at your configuration repository:" }</p>
                    <Command text={INIT} />
                    <p>
                        <a href="#/manual/getting-started">{ "Getting started →" }</a>
                    </p>
                </Stack>
            </section>
        </main>
    }
}
