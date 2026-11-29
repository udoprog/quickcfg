fn style() -> sockel_build::Config {
    sockel_build::Config::new()
        .local("style/")
        .prefix("site-")
        .with("manual-anchor-room", "var(--site-anchor-room)")
        .with("markdown-pre-bg", "var(--terminal-bg)")
        .with("markdown-pre-text", "var(--terminal-text)")
}
