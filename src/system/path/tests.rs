use super::*;
use crate::testing::empty_config;
use crate::{
    Data, FileSystem, Opts, State, Timestamp, UnitAllocator, git, http, packages, unit::UnitInput,
};
use clap::Parser;
use fanfare::testing::Recorder;
use std::collections::HashMap;
use std::io;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use terrarium::Real;

/// A user `Path` in memory.
#[derive(Debug, Default)]
struct Fake {
    value: Mutex<Option<String>>,
    broadcasts: AtomicUsize,
}

impl Fake {
    fn new(value: Option<&str>) -> Arc<Self> {
        Arc::new(Self {
            value: Mutex::new(value.map(str::to_owned)),
            broadcasts: AtomicUsize::new(0),
        })
    }

    fn value(&self) -> Option<String> {
        self.value.lock().unwrap().clone()
    }
}

impl UserPath for Fake {
    fn get(&self) -> io::Result<Option<String>> {
        Ok(self.value())
    }

    fn set(&self, value: &str) -> io::Result<()> {
        *self.value.lock().unwrap() = Some(value.to_owned());
        Ok(())
    }

    fn broadcast(&self) -> io::Result<()> {
        self.broadcasts.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

fn strings(entries: &[&str]) -> Vec<String> {
    entries.iter().map(|e| e.to_string()).collect()
}

#[test]
fn value_puts_wanted_first_and_keeps_the_users() {
    let wanted = strings(&["%USERPROFILE%\\.cargo\\bin", "C:\\tools"]);

    assert_eq!(
        user_path_value(Some("C:\\mine;D:\\other"), &wanted, &[]).as_deref(),
        Some("%USERPROFILE%\\.cargo\\bin;C:\\tools;C:\\mine;D:\\other"),
    );

    assert_eq!(
        user_path_value(None, &wanted, &[]).as_deref(),
        Some("%USERPROFILE%\\.cargo\\bin;C:\\tools"),
    );
}

#[test]
fn value_unchanged_when_as_wanted() {
    let wanted = strings(&["%USERPROFILE%\\.cargo\\bin"]);
    let recorded = wanted.clone();

    assert_eq!(
        user_path_value(
            Some("%USERPROFILE%\\.cargo\\bin;C:\\mine"),
            &wanted,
            &recorded
        ),
        None
    );

    // Empty entries are not a difference.
    assert_eq!(
        user_path_value(
            Some("%USERPROFILE%\\.cargo\\bin;;C:\\mine;"),
            &wanted,
            &recorded
        ),
        None
    );

    assert_eq!(user_path_value(None, &[], &[]), None);
    assert_eq!(user_path_value(Some(""), &[], &[]), None);
}

#[test]
fn value_moves_wanted_to_the_front() {
    let wanted = strings(&["C:\\a", "C:\\b"]);

    assert_eq!(
        user_path_value(Some("C:\\mine;C:\\b;C:\\a"), &wanted, &wanted).as_deref(),
        Some("C:\\a;C:\\b;C:\\mine"),
    );

    // The user's own copy of a wanted entry is not kept twice.
    assert_eq!(
        user_path_value(Some("c:\\A\\;C:\\mine"), &wanted, &[]).as_deref(),
        Some("C:\\a;C:\\b;C:\\mine"),
    );
}

#[test]
fn value_removes_entries_no_longer_wanted() {
    let wanted = strings(&["C:\\a"]);
    let recorded = strings(&["C:\\a", "C:\\gone"]);

    assert_eq!(
        user_path_value(Some("C:\\a;C:\\gone;C:\\mine"), &wanted, &recorded).as_deref(),
        Some("C:\\a;C:\\mine"),
    );

    assert_eq!(
        user_path_value(Some("C:\\gone;C:\\mine"), &[], &recorded).as_deref(),
        Some("C:\\mine"),
    );

    assert_eq!(
        user_path_value(Some("C:\\gone"), &[], &recorded).as_deref(),
        Some(""),
    );
}

#[test]
fn entries_under_home_use_userprofile() {
    let home = Path::new("/home/me");

    assert_eq!(
        windows_entry(Path::new("/home/me/.cargo/bin"), home).unwrap(),
        "%USERPROFILE%\\.cargo\\bin"
    );
    assert_eq!(
        windows_entry(Path::new("/home/me"), home).unwrap(),
        "%USERPROFILE%"
    );
    assert_eq!(
        windows_entry(Path::new("/opt/tools"), home).unwrap(),
        "/opt/tools"
    );

    for bad in ["/home/me/a;b", "/home/me/100%", "/opt/a\"b", "/opt/a\nb"] {
        let error = windows_entry(Path::new(bad), home).unwrap_err();
        assert!(
            error.to_string().contains("unsupported character"),
            "{error}"
        );
    }
}

/// Plan `paths` against `user_path` with the directories under `root/home`,
/// then apply what was planned, returning the state it leaves.
fn plan_and_apply<'a>(
    root: &Path,
    paths: &[&str],
    user_path: &Arc<Fake>,
    state: &mut State<'a>,
) -> Vec<String> {
    plan_and_apply_after(root, paths, user_path, state, || {})
}

/// Like [`plan_and_apply`], calling `between` once planned.
fn plan_and_apply_after<'a>(
    root: &Path,
    paths: &[&str],
    user_path: &Arc<Fake>,
    state: &mut State<'a>,
    between: impl FnOnce(),
) -> Vec<String> {
    let home = root.join("home");

    let dirs = Dirs {
        bin: Some(home.join(".local/bin")),
        data: home.join(".local/share"),
        cache: home.join(".cache"),
        config: home.join(".config"),
        home,
    };

    let system = Paths {
        id: None,
        requires: Vec::new(),
        paths: paths.iter().map(|p| Template::parse(p).unwrap()).collect(),
    };

    let opts = Opts::try_parse_from(["qc"]).unwrap();
    let facts = Facts::new([]);
    let data = Data::new(None, []);
    let packages = <packages::Provider as Default>::default();
    let allocator = UnitAllocator::default();
    let fs = Real.into();
    let file_system = FileSystem::new(&fs, &root.join(".state"), &allocator, &data);
    let git_system = git::setup().unwrap();
    let environment = HashMap::from([("HOME".to_string(), "/home/me".to_string())]);
    let scope = Recorder::new();
    let unchanged = Mutex::new(Vec::new());
    let now = state.now;

    let units = {
        let read = &*state;

        system
            .apply_user_path(
                SystemInput {
                    root,
                    dirs: Some(&dirs),
                    facts: &facts,
                    data: &data,
                    environment: &environment,
                    packages: &packages,
                    allocator: &allocator,
                    file_system: &file_system,
                    state: read,
                    now,
                    opts: &opts,
                    scope: &scope,
                    unchanged: &unchanged,
                },
                user_path.clone(),
            )
            .unwrap()
    };

    let descriptions = units.iter().map(|u| u.unit().to_string()).collect();

    between();

    for unit in units {
        let config = state.config;
        let mut local = State::new(config, now);

        unit.apply(UnitInput {
            fs: &Real.into(),
            packages: &packages,
            data: &data,
            read_state: &*state,
            state: &mut local,
            now,
            git_system: &*git_system,
            http: &http::Network,
            scope: &scope,
        })
        .unwrap();

        state.extend(local);
    }

    descriptions
}

#[test]
fn plans_and_applies_the_user_path() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("home/.cargo/bin")).unwrap();
    std::fs::create_dir_all(root.join("home/.local/bin")).unwrap();

    let config = empty_config();
    let mut state = State::new(&config, Timestamp::now());
    let fake = Fake::new(Some("C:\\mine"));

    let paths = [
        "qc://home/.local/bin",
        "qc://home/missing",
        "qc://home/.cargo/bin",
    ];

    let units = plan_and_apply(root, &paths, &fake, &mut state);
    assert_eq!(units.len(), 1, "{units:?}");
    assert_eq!(
        fake.value().as_deref(),
        Some("%USERPROFILE%\\.local\\bin;%USERPROFILE%\\.cargo\\bin;C:\\mine")
    );
    assert_eq!(fake.broadcasts.load(Ordering::Relaxed), 1);
    assert_eq!(
        state.path_entries,
        strings(&["%USERPROFILE%\\.local\\bin", "%USERPROFILE%\\.cargo\\bin"])
    );

    // Nothing is planned once it is as wanted.
    let units = plan_and_apply(root, &paths, &fake, &mut state);
    assert!(units.is_empty(), "{units:?}");
    assert_eq!(fake.broadcasts.load(Ordering::Relaxed), 1);

    // The user adds an entry of their own, and one directory is dropped from
    // the configuration: it is taken out, theirs kept.
    fake.set("C:\\first;%USERPROFILE%\\.local\\bin;%USERPROFILE%\\.cargo\\bin;C:\\mine")
        .unwrap();

    let units = plan_and_apply(root, &paths[1..], &fake, &mut state);
    assert_eq!(units.len(), 1, "{units:?}");
    assert_eq!(
        fake.value().as_deref(),
        Some("%USERPROFILE%\\.cargo\\bin;C:\\first;C:\\mine")
    );
    assert_eq!(state.path_entries, strings(&["%USERPROFILE%\\.cargo\\bin"]));

    // With none of the directories left, quickcfg's entries go.
    let units = plan_and_apply(root, &["qc://home/missing"], &fake, &mut state);
    assert_eq!(units.len(), 1, "{units:?}");
    assert_eq!(fake.value().as_deref(), Some("C:\\first;C:\\mine"));
    assert!(state.path_entries.is_empty());
    assert!(state.path_entries_dirty);

    // And nothing is read or planned with none recorded.
    let units = plan_and_apply(root, &["qc://home/missing"], &fake, &mut state);
    assert!(units.is_empty(), "{units:?}");
}

#[test]
fn applies_to_the_value_there_is_by_then() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("home/bin")).unwrap();

    let config = empty_config();
    let mut state = State::new(&config, Timestamp::now());
    state.record_path_entries(strings(&["C:\\gone"]));
    let fake = Fake::new(Some("C:\\gone;C:\\mine"));

    // An installer adds an entry between planning and applying.
    let units = plan_and_apply_after(root, &["qc://home/bin"], &fake, &mut state, || {
        fake.set("C:\\installed;C:\\gone;C:\\mine").unwrap();
    });

    assert_eq!(
        units,
        ["set user Path to `%USERPROFILE%\\bin;C:\\mine` (was `C:\\gone;C:\\mine`)"]
    );
    assert_eq!(
        fake.value().as_deref(),
        Some("%USERPROFILE%\\bin;C:\\installed;C:\\mine")
    );
    assert_eq!(state.path_entries, strings(&["%USERPROFILE%\\bin"]));
}

#[test]
fn value_already_as_wanted_by_then_is_only_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("home/bin")).unwrap();

    let config = empty_config();
    let mut state = State::new(&config, Timestamp::now());
    let fake = Fake::new(Some("C:\\mine"));

    plan_and_apply_after(root, &["qc://home/bin"], &fake, &mut state, || {
        fake.set("%USERPROFILE%\\bin;C:\\mine").unwrap();
    });

    assert_eq!(fake.value().as_deref(), Some("%USERPROFILE%\\bin;C:\\mine"));
    assert_eq!(fake.broadcasts.load(Ordering::Relaxed), 0);
    assert_eq!(state.path_entries, strings(&["%USERPROFILE%\\bin"]));
}
