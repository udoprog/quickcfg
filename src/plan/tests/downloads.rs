use super::*;
use reqwest::StatusCode;
use std::slice;

const DOWNLOAD: &str = r#"
[[systems]]
type = "download"
url = "https://example.com/file"
path = "out/file"
"#;

const DOWNLOAD_AND_RUN: &str = r#"
[[systems]]
type = "download-and-run"
id = "program"
url = "https://example.com/program"
"#;

/// Plan and run, returning the ids which have run once, or what failed.
fn run(t: &Fixture, systems: &str) -> Result<Vec<String>, String> {
    let config = empty_config();
    let data = Data::new(None, []);
    let mut state = State::new(&config, Timestamp::now());
    let plan = t.build(&[], systems, &data, &state).unwrap();
    let recorder = Recorder::new();
    let result = t.execute(plan, &config, &data, &mut state, &recorder);
    let once = state.once.into_keys().collect::<Vec<_>>();

    if result.is_err() {
        assert!(once.is_empty(), "{once:?}");
        return Err(reported(&recorder.end()));
    }

    Ok(once)
}

fn names(t: &Fixture, dir: &Path) -> Vec<PathBuf> {
    let entries = t.fs.read_dir(dir).unwrap();
    entries.map(|e| e.unwrap().path()).collect()
}

#[test]
fn saves_the_body() {
    let mut t = Fixture::new();
    t.http.body = "contents";
    let file = t.root().join(native("out/file"));

    run(&t, DOWNLOAD).unwrap();
    assert_eq!(t.read(&file), "contents");
    assert_eq!(names(&t, &t.root().join("out")), slice::from_ref(&file));

    // It is there, so it is not downloaded again.
    t.http.body = "other";
    run(&t, DOWNLOAD).unwrap();
    assert_eq!(t.read(&file), "contents");
}

#[test]
fn error_pages_are_not_saved() {
    for status in [StatusCode::NOT_FOUND, StatusCode::INTERNAL_SERVER_ERROR] {
        let mut t = Fixture::new();
        t.http.status = status;
        t.http.body = "error page";

        let error = run(&t, DOWNLOAD).unwrap_err();
        let expected =
            format!("downloading https://example.com/file: the server responded with {status}");
        assert!(error.contains(&expected), "{error}");
        assert!(names(&t, &t.root().join("out")).is_empty());
    }
}

#[test]
fn partial_files_are_not_saved() {
    let mut t = Fixture::new();
    t.http.body = "cont";
    t.http.cut = true;

    let error = run(&t, DOWNLOAD).unwrap_err();
    assert!(error.contains("connection cut"), "{error}");
    assert!(names(&t, &t.root().join("out")).is_empty());

    t.http.body = "contents";
    t.http.cut = false;
    run(&t, DOWNLOAD).unwrap();
    assert_eq!(t.read(t.root().join(native("out/file"))), "contents");
}

#[test]
fn what_a_killed_run_left_is_replaced() {
    let mut t = Fixture::new();
    t.http.body = "contents";
    let file = t.root().join(native("out/file"));
    t.write(
        file_system::temporary_path(&file),
        "longer partial contents",
    );

    run(&t, DOWNLOAD).unwrap();
    assert_eq!(t.read(&file), "contents");
    assert_eq!(names(&t, &t.root().join("out")), [file]);
}

#[test]
fn failed_downloads_are_not_run() {
    for (status, cut) in [(StatusCode::NOT_FOUND, false), (StatusCode::OK, true)] {
        let mut t = Fixture::new();
        t.mkdir(&t.root().join(".state"));
        t.http.status = status;
        t.http.body = "exit 0";
        t.http.cut = cut;

        // Every run downloads it again, rather than running what is there.
        for _ in 0..2 {
            let error = run(&t, DOWNLOAD_AND_RUN).unwrap_err();
            assert!(
                error.contains("downloading https://example.com/program"),
                "{error}"
            );
            assert!(names(&t, &t.root().join(".state")).is_empty());
        }
    }
}
