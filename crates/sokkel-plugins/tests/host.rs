//! Plugins as programs: run once with `/bin/sh`, and in a session with this program itself, started
//! again with the word `plugin`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::os::unix::fs::PermissionsExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sokkel_plugins::{
    ASK, Cancel, Error, Limits, NOT_ENABLED, Origin, Plugins, Settings, in_folders, on_path, serve,
};
use tempfile::{TempDir, tempdir};

fn main() {
    if std::env::args().nth(1).as_deref() == Some("plugin") {
        return plugin();
    }
    if std::env::args().nth(1).as_deref() == Some("app") {
        return app();
    }
    let only = std::env::args().nth(1).filter(|arg| !arg.starts_with('-'));
    let mut failed = 0;
    let tests: &[(&str, fn())] = &[
        ("folders_say_what_is_wrong", folders_say_what_is_wrong),
        (
            "a_program_on_the_path_is_asked_once_enabled",
            a_program_on_the_path_is_asked_once_enabled,
        ),
        ("the_words_are_one_argument", the_words_are_one_argument),
        ("what_goes_wrong_once_is_said", what_goes_wrong_once_is_said),
        ("output_is_what_was_printed", output_is_what_was_printed),
        (
            "errors_are_shown_when_asked_for",
            errors_are_shown_when_asked_for,
        ),
        (
            "once_ends_with_all_it_started",
            once_ends_with_all_it_started,
        ),
        (
            "variables_are_given_and_withheld",
            variables_are_given_and_withheld,
        ),
        (
            "a_session_answers_many_at_a_time",
            a_session_answers_many_at_a_time,
        ),
        ("a_cancelled_request_is_told", a_cancelled_request_is_told),
        (
            "a_session_that_dies_starts_at_the_next_request",
            a_session_that_dies_starts_at_the_next_request,
        ),
        (
            "a_line_that_is_no_message_ends_it",
            a_line_that_is_no_message_ends_it,
        ),
        ("sessions_end", sessions_end),
        ("one_plugin_asks_another", one_plugin_asks_another),
        (
            "a_call_shares_the_time_and_the_cancelling",
            a_call_shares_the_time_and_the_cancelling,
        ),
        (
            "an_answer_after_the_cancelling_is_none",
            an_answer_after_the_cancelling_is_none,
        ),
        (
            "an_answer_after_the_time_is_none",
            an_answer_after_the_time_is_none,
        ),
    ];
    for (name, test) in tests.iter().filter(|(name, _)| {
        only.as_ref()
            .is_none_or(|only| name.contains(only.as_str()))
    }) {
        let went = catch_unwind(AssertUnwindSafe(test)).is_ok();
        println!("test {name} ... {}", if went { "ok" } else { "FAILED" });
        failed += usize::from(!went);
    }
    println!("{failed} failed");
    std::process::exit(i32::from(failed > 0));
}

/// The plugin this program is when it is asked to be one.
fn plugin() {
    let served = serve(|request, asked| match request.method.as_str() {
        "echo" => Ok(request.params.clone()),
        "who" => Ok(json!(request.from)),
        "pid" => Ok(json!(std::process::id())),
        "slow" => {
            let started = Instant::now();
            while !asked.is_cancelled() && started.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(5));
            }
            if let Some(file) = request.params.as_str().filter(|_| asked.is_cancelled()) {
                std::fs::write(file, "cancelled").map_err(|error| error.to_string())?;
            }
            Ok(Value::Null)
        }
        "until" => {
            let file = request.params.as_str().unwrap_or_default();
            while !Path::new(file).exists() && !asked.is_cancelled() {
                std::thread::sleep(Duration::from_micros(200));
            }
            Ok(json!("done"))
        }
        "big" => Ok(json!("x".repeat(5000))),
        "garbage" => {
            println!("hello there");
            Ok(Value::Null)
        }
        "die" => {
            eprintln!("first\nit is too hot");
            std::process::exit(3)
        }
        "pass" => {
            let of = |key: &str| request.params[key].as_str().unwrap_or_default().to_owned();
            let answer = asked.call(
                &of("plugin"),
                &of("method"),
                request.params["params"].clone(),
            );
            Ok(match answer {
                Ok(result) => json!({"result": result}),
                Err(why) => json!({"error": why.error, "code": why.code}),
            })
        }
        other => Err(format!("there is no {other}")),
    });
    served.unwrap();
}

fn add(folder: &Path, id: &str, manifest: &Value) {
    std::fs::create_dir_all(folder.join(id)).unwrap();
    std::fs::write(folder.join(id).join("plugin.json"), manifest.to_string()).unwrap();
}

fn once(script: &str) -> Value {
    json!({"name": "Once", "run": ["/bin/sh", "-c", script, "sh"]})
}

fn session(more: Value) -> Value {
    let own = std::env::current_exe().unwrap();
    let mut manifest = json!({"name": "Stays", "mode": "session", "run": [own, "plugin"]});
    for (key, value) in more.as_object().unwrap() {
        manifest[key] = value.clone();
    }
    manifest
}

/// These plugins, all enabled.
fn plugins(settings: Settings, all: &[(&str, Value)]) -> (TempDir, Plugins) {
    let folder = tempdir().unwrap();
    for (id, manifest) in all {
        add(folder.path(), id, manifest);
    }
    let plugins = Plugins::new(in_folders([folder.path()]), settings);
    for (id, _) in all {
        plugins.enable(id).unwrap();
    }
    (folder, plugins)
}

fn within(time: Duration) -> Settings {
    Settings {
        limits: Limits {
            time,
            ..Limits::default()
        },
        ..Settings::default()
    }
}

fn call(plugins: &Plugins, method: &str, params: Value) -> Result<Value, Error> {
    plugins.call("a", method, params, &Cancel::new())
}

fn folders_say_what_is_wrong() {
    let (one, two) = (tempdir().unwrap(), tempdir().unwrap());
    add(one.path(), "a", &once(""));
    add(two.path(), "a", &once(""));
    add(two.path(), "B c", &once(""));
    add(two.path(), ".git", &once(""));
    std::fs::create_dir(two.path().join("empty")).unwrap();
    let found = in_folders([one.path(), two.path(), Path::new("/not/there")]);
    let ids: Vec<&str> = found.iter().map(|found| found.id.as_str()).collect();
    assert_eq!(ids, ["a", "B c", "a", "empty"]);
    let wrong = |at: usize| {
        found[at]
            .manifest
            .clone()
            .unwrap()
            .err()
            .unwrap_or_default()
    };
    assert_eq!(wrong(0), "");
    assert!(wrong(1).contains("lowercase"), "{}", wrong(1));
    assert!(wrong(2).contains("comes first"), "{}", wrong(2));
    assert!(wrong(3).starts_with("plugin.json"), "{}", wrong(3));
    let plugins = Plugins::new(found, Settings::default());
    assert_eq!(plugins.found().len(), 3);
    plugins.enable("a").unwrap();
    assert!(matches!(plugins.enable("empty"), Err(Error::Refused(_))));
    assert!(matches!(plugins.enable("none"), Err(Error::Unknown(_))));
}

fn a_program_on_the_path_is_asked_once_enabled() {
    let folder = tempdir().unwrap();
    let ran = folder.path().join("ran");
    let program = folder.path().join("app-plugin-hi");
    let script = format!(
        "#!/bin/sh\ntouch '{}'\n[ \"$1\" = manifest ] && echo '{{\"name\":\"Hi\",\"run\":[\"hi\",\"say\"]}}' && exit\n\
         printf '{{\"got\":\"%s %s\"}}' \"$1\" \"$2\"\n",
        ran.display()
    );
    std::fs::write(&program, script).unwrap();
    std::fs::write(folder.path().join("app-plugin-text"), "no program").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let found = on_path("app-plugin-", [folder.path().to_owned(), "relative".into()]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].origin, Origin::Program(program));
    let plugins = Plugins::new(found, Settings::default());
    assert!(!ran.exists(), "nothing runs before it is enabled");
    assert_eq!(plugins.enable("hi").unwrap().name, "Hi");
    let answer = plugins.ask("hi", "Ada", &Cancel::new()).unwrap();
    assert_eq!(answer.value, json!({"got": "say Ada"}));
}

fn the_words_are_one_argument() {
    let print = r#"printf '{"n": %s, "words": "%s", "cache": %s}' "$#" "$1" "$([ "$1" = now ] && echo false || echo true)""#;
    let (_folder, plugins) = plugins(Settings::default(), &[("a", once(print))]);
    let answer = plugins
        .ask("a", "it's $(id) \u{e5}", &Cancel::new())
        .unwrap();
    assert_eq!(
        (&answer.value["n"], &answer.value["words"]),
        (&json!(1), &json!("it's $(id) \u{e5}"))
    );
    assert!(answer.cache);
    assert!(!plugins.ask("a", "now", &Cancel::new()).unwrap().cache);
    assert_eq!(
        call(&plugins, ASK, json!({"words": "b"})).unwrap()["words"],
        "b"
    );
    assert!(matches!(
        call(&plugins, "other", json!({})),
        Err(Error::Refused(_))
    ));
}

fn what_goes_wrong_once_is_said() {
    let run = |script: &str| {
        let mut settings = within(Duration::from_millis(1500));
        settings.limits.bytes = 1000;
        let (_folder, plugins) = plugins(settings, &[("a", once(script))]);
        plugins.ask("a", "", &Cancel::new()).unwrap_err()
    };
    assert_eq!(
        run("echo first >&2; echo not signed in >&2; exit 4"),
        Error::Ended("not signed in".into())
    );
    assert!(run("exit 3").to_string().contains('3'));
    assert!(matches!(run("echo hello"), Error::Unreadable(_)));
    assert!(matches!(run("echo '[]'"), Error::Unreadable(_)));
    assert!(
        run("yes | head -c 3000000")
            .to_string()
            .contains("over 1000 bytes")
    );
    let started = Instant::now();
    assert!(matches!(run("sleep 20"), Error::TimedOut(_)));
    assert!(started.elapsed() < Duration::from_secs(5));
    let (_folder, plugins) = plugins(
        Settings::default(),
        &[("a", json!({"name": "Lost", "run": ["./not-here"]}))],
    );
    assert!(matches!(
        plugins.ask("a", "", &Cancel::new()),
        Err(Error::NotStarted(_))
    ));
}

fn output_is_what_was_printed() {
    let mut settings = Settings::default();
    settings.limits.bytes = 1000;
    let print = r#"[ "$1" = fail ] && { echo no >&2; exit 2; }; [ "$1" = much ] && yes | head -c 3000
        printf '%s:%s\n\377' "$#" "$2""#;
    let (_folder, plugins) = plugins(settings, &[("a", once(print)), ("s", session(json!({})))]);
    let output = |id: &str, arguments: &[&str]| plugins.output(id, arguments, &Cancel::new());
    // none is not the same as an empty one
    assert_eq!(output("a", &[]).unwrap(), b"0:\n\xff");
    assert_eq!(output("a", &[""]).unwrap(), b"1:\n\xff");
    assert_eq!(
        output("a", &["x", "a b $(id)"]).unwrap(),
        b"2:a b $(id)\n\xff"
    );
    assert_eq!(output("a", &["fail"]), Err(Error::Ended("no".into())));
    assert!(matches!(output("a", &["much"]), Err(Error::Unreadable(_))));
    assert!(matches!(output("s", &[]), Err(Error::Refused(_))));
    let cancel = Cancel::new();
    cancel.cancel();
    assert_eq!(plugins.output("a", &[], &cancel), Err(Error::Cancelled));
    plugins.disable("a");
    assert!(matches!(output("a", &[]), Err(Error::NotEnabled(_))));
}

/// The app this program is for [`errors_are_shown_when_asked_for`]: what it writes to standard error
/// is what its plugins wrote.
fn app() {
    let settings = Settings {
        shows_errors: std::env::args().nth(2).as_deref() == Some("shows"),
        ..Settings::default()
    };
    let once = once("echo one >&2; echo two >&2; echo '{}'");
    let (_folder, plugins) = plugins(settings, &[("a", session(json!({}))), ("b", once)]);
    plugins.ask("b", "", &Cancel::new()).unwrap();
    call(&plugins, "die", Value::Null).unwrap_err();
    call(&plugins, "garbage", Value::Null).unwrap_err();
}

fn errors_are_shown_when_asked_for() {
    let run = |shows: &str| {
        let own = std::env::current_exe().unwrap();
        let ran = std::process::Command::new(own)
            .args(["app", shows])
            .output();
        let ran = ran.unwrap();
        assert!(ran.status.success());
        String::from_utf8(ran.stderr).unwrap()
    };
    assert_eq!(
        run("shows"),
        "one\ntwo\nfirst\nit is too hot\nhello there\n"
    );
    assert_eq!(run("hides"), "");
}

fn once_ends_with_all_it_started() {
    let folder = tempdir().unwrap();
    let mark = folder.path().join("mark");
    let script = format!(
        "(sleep 1; touch '{}') & [ \"$1\" = wait ] && sleep 20; echo '{{}}'",
        mark.display()
    );
    let (_folder, plugins) = plugins(Settings::default(), &[("a", once(&script))]);
    // by itself, leaving something running
    plugins.ask("a", "", &Cancel::new()).unwrap();
    // and when it is no longer waited for
    let cancel = Cancel::new();
    let started = Instant::now();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(200));
            cancel.cancel();
        });
        assert_eq!(plugins.ask("a", "wait", &cancel), Err(Error::Cancelled));
    });
    assert!(started.elapsed() < Duration::from_secs(5));
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!mark.exists());
}

fn variables_are_given_and_withheld() {
    let settings = Settings {
        env: vec![("GIVEN".into(), "yes".into())],
        withheld: vec!["HOME".into()],
        path: vec!["/added/here".into()],
        ..Settings::default()
    };
    let print = r#"printf '{"given": "%s", "home": "%s", "path": "%s"}' "$GIVEN" "$HOME" "$PATH""#;
    let (_folder, plugins) = plugins(settings, &[("a", once(print))]);
    let value = plugins.ask("a", "", &Cancel::new()).unwrap().value;
    assert_eq!(
        (&value["given"], &value["home"]),
        (&json!("yes"), &json!(""))
    );
    assert!(value["path"].as_str().unwrap().ends_with(":/added/here"));
}

fn a_session_answers_many_at_a_time() {
    let mut settings = Settings::default();
    settings.limits.bytes = 2000;
    let (_folder, plugins) = plugins(settings, &[("a", session(json!({})))]);
    let pid = call(&plugins, "pid", Value::Null).unwrap();
    std::thread::scope(|scope| {
        for n in 0..20 {
            let plugins = &plugins;
            scope.spawn(move || assert_eq!(call(plugins, "echo", json!([n])), Ok(json!([n]))));
        }
    });
    assert_eq!(
        call(&plugins, "nothing", Value::Null),
        Err(Error::Failed("there is no nothing".into()))
    );
    let big = call(&plugins, "big", Value::Null).unwrap_err();
    assert!(big.to_string().contains("over 2000 bytes"), "{big}");
    assert_eq!(call(&plugins, "who", Value::Null), Ok(Value::Null));
    assert_eq!(
        call(&plugins, "pid", Value::Null),
        Ok(pid),
        "it is the same session all along"
    );
    assert!(matches!(
        plugins.ask("a", "", &Cancel::new()),
        Err(Error::Refused(_))
    ));
}

fn seen(file: &Path) -> bool {
    let until = Instant::now() + Duration::from_secs(3);
    while !file.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    file.exists()
}

fn a_cancelled_request_is_told() {
    let (folder, plugins) = plugins(
        within(Duration::from_millis(1500)),
        &[("a", session(json!({})))],
    );
    let cancel = Cancel::new();
    let mark = folder.path().join("cancelled");
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(200));
            cancel.cancel();
        });
        assert_eq!(
            plugins.call("a", "slow", json!(mark), &cancel),
            Err(Error::Cancelled)
        );
    });
    assert!(seen(&mark));
    let mark = folder.path().join("late");
    assert!(matches!(
        call(&plugins, "slow", json!(mark)),
        Err(Error::TimedOut(_))
    ));
    assert!(seen(&mark));
    assert_eq!(call(&plugins, "echo", json!(1)), Ok(json!(1)));
}

fn a_session_that_dies_starts_at_the_next_request() {
    let (_folder, plugins) = plugins(Settings::default(), &[("a", session(json!({})))]);
    assert_eq!(plugins.sessions(), 0, "none is started before it is asked");
    let first = call(&plugins, "pid", Value::Null).unwrap();
    assert_eq!(
        call(&plugins, "die", Value::Null),
        Err(Error::Ended("it is too hot".into()))
    );
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(plugins.sessions(), 0, "it is not started again by itself");
    assert_ne!(call(&plugins, "pid", Value::Null).unwrap(), first);
}

fn a_line_that_is_no_message_ends_it() {
    let (_folder, plugins) = plugins(Settings::default(), &[("a", session(json!({})))]);
    let said = call(&plugins, "garbage", Value::Null).unwrap_err();
    assert!(said.to_string().contains("no message"), "{said}");
    let mut settings = Settings::default();
    settings.limits.bytes = 1000;
    let endless = json!({"name": "Endless", "mode": "session", "run": ["/bin/sh", "-c", "yes x | tr -d '\\n'"]});
    let (_folder, plugins) = plugins_of(settings, endless);
    let said = call(&plugins, "any", Value::Null).unwrap_err();
    assert!(said.to_string().contains("over 1000 bytes"), "{said}");
}

fn plugins_of(settings: Settings, manifest: Value) -> (TempDir, Plugins) {
    plugins(settings, &[("a", manifest)])
}

fn is_up(pid: &Value) -> bool {
    let kill = std::process::Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .output();
    kill.unwrap().status.success()
}

fn sessions_end() {
    let (_folder, plugins) = plugins(Settings::default(), &[("a", session(json!({})))]);
    let pid = call(&plugins, "pid", Value::Null).unwrap();
    plugins.end_idle(Duration::from_secs(60));
    assert!(is_up(&pid));
    plugins.end_idle(Duration::ZERO);
    assert!(!is_up(&pid));
    let pid = call(&plugins, "pid", Value::Null).unwrap();
    plugins.disable("a");
    assert!(!is_up(&pid));
    assert_eq!(
        call(&plugins, "pid", Value::Null),
        Err(Error::NotEnabled("a".into()))
    );
    plugins.enable("a").unwrap();
    let pid = call(&plugins, "pid", Value::Null).unwrap();
    drop(plugins);
    assert!(!is_up(&pid));
    // one that does not listen is ended all the same
    let deaf =
        json!({"name": "Deaf", "mode": "session", "run": ["/bin/sh", "-c", "exec sleep 30"]});
    let (_folder, plugins) = plugins_of(within(Duration::from_millis(100)), deaf);
    assert!(matches!(
        call(&plugins, "any", Value::Null),
        Err(Error::TimedOut(_))
    ));
    let started = Instant::now();
    drop(plugins);
    assert!(started.elapsed() < Duration::from_secs(3));
}

fn pass(plugin: &str, method: &str, params: Value) -> Value {
    json!({"plugin": plugin, "method": method, "params": params})
}

fn one_plugin_asks_another() {
    let offers = json!([{"name": "echo"}, {"name": "who"}, {"name": "pass"}, {"name": "ask"}]);
    let a = json!({"calls": ["b.who", "b.pid", "b.pass", "c.ask", "off.who", "none.who"], "offers": offers});
    let b = json!({"calls": ["a.who", "c.ask"], "offers": offers});
    let mut c = once(r#"printf '{"heard": "%s"}' "$1""#);
    c["offers"] = offers.clone();
    let (_folder, plugins) = plugins(
        Settings {
            limits: Limits {
                depth: 2,
                ..Limits::default()
            },
            ..Settings::default()
        },
        &[
            ("a", session(a)),
            ("b", session(b)),
            ("c", c),
            ("off", session(json!({"offers": offers}))),
        ],
    );
    plugins.disable("off");
    let passed = |to: Value| call(&plugins, "pass", to).unwrap();
    assert_eq!(
        passed(pass("b", "who", Value::Null)),
        json!({"result": "a"})
    );
    assert_eq!(
        passed(pass("c", "ask", json!({"words": "hi"}))),
        json!({"result": {"heard": "hi"}}),
        "one that runs once can be asked"
    );
    let off = passed(pass("off", "who", Value::Null));
    assert_eq!(off["code"], NOT_ENABLED);
    assert!(!plugins.is_enabled("off"));
    for (to, says) in [
        (
            pass("b", "echo", Value::Null),
            "does not declare that it calls b.echo",
        ),
        (pass("b", "pid", Value::Null), "does not offer pid"),
        (pass("none", "who", Value::Null), "no plugin none"),
    ] {
        let answer = passed(to);
        assert!(answer["error"].as_str().unwrap().contains(says), "{answer}");
        assert_eq!(answer["code"], Value::Null);
    }
    let back = passed(pass("b", "pass", pass("a", "who", Value::Null)));
    assert!(
        back["result"]["error"]
            .as_str()
            .unwrap()
            .contains("asking already"),
        "{back}"
    );
    let deep = passed(pass("b", "pass", pass("c", "ask", json!({"words": "x"}))));
    assert!(
        deep["result"]["error"]
            .as_str()
            .unwrap()
            .contains("in a row"),
        "{deep}"
    );
}

fn a_call_shares_the_time_and_the_cancelling() {
    let a = session(json!({"calls": ["b.slow"]}));
    let b = session(json!({"offers": [{"name": "slow"}]}));
    let (folder, plugins) = plugins(Settings::default(), &[("a", a), ("b", b)]);
    let (cancel, mark) = (Cancel::new(), folder.path().join("cancelled"));
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(500));
            cancel.cancel();
        });
        let answer = plugins.call("a", "pass", pass("b", "slow", json!(mark)), &cancel);
        assert_eq!(answer, Err(Error::Cancelled));
    });
    assert!(seen(&mark));
}

/// The plugin answers right after the cancelling, before the host looks again.
fn an_answer_after_the_cancelling_is_none() {
    let (folder, plugins) = plugins(Settings::default(), &[("a", session(json!({})))]);
    for round in 0..20 {
        let (cancel, file) = (Cancel::new(), folder.path().join(format!("go-{round}")));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(20));
                cancel.cancel();
                std::fs::write(&file, "go").unwrap();
            });
            let answer = plugins.call("a", "until", json!(file), &cancel);
            assert_eq!(answer, Err(Error::Cancelled), "round {round}");
        });
    }
}

/// `b` runs out of time, and `a` answers with that, before the host looks again.
fn an_answer_after_the_time_is_none() {
    let time = Duration::from_millis(60);
    let settings = Settings {
        limits: Limits {
            time,
            ..Limits::default()
        },
        ..Settings::default()
    };
    let a = session(json!({"calls": ["b.slow"]}));
    let b = session(json!({"offers": [{"name": "slow"}]}));
    let (_folder, plugins) = plugins(settings, &[("a", a), ("b", b)]);
    for round in 0..20 {
        let answer = call(&plugins, "pass", pass("b", "slow", Value::Null));
        assert_eq!(answer, Err(Error::TimedOut(time)), "round {round}");
    }
}
