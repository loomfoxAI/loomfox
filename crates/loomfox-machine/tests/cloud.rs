//! The machine agent against a stand-in Cloud: enrollment, the saved sign-in and heartbeats.
//! Nothing here reaches a real server; every folder is a temporary one. Unix only: the code
//! file's owner and mode are checked the Unix way.

#![cfg(unix)]

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use loomfox_machine::load::Load;
use loomfox_machine::{Beat, Config, Machine, Secret};
use serde_json::{Value, json};

/// A request the stand-in saw.
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    auth: Option<String>,
    body: String,
}

type Answer = Box<dyn Fn(&Seen) -> (u16, Value) + Send + Sync>;

/// A stand-in Cloud on a local port, answering each request with `answer`.
struct Cloud {
    url: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Cloud {
    fn start(answer: impl Fn(&Seen) -> (u16, Value) + Send + Sync + 'static) -> Self {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.server_addr().to_ip().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let answer: Answer = Box::new(answer);
        {
            let seen = seen.clone();
            std::thread::spawn(move || {
                for mut request in server.incoming_requests() {
                    let mut body = String::new();
                    let _ = request.as_reader().read_to_string(&mut body);
                    let auth = request.headers().iter().find(|h| h.field.equiv("Authorization")).map(|h| h.value.to_string());
                    let one = Seen { method: request.method().to_string(), path: request.url().to_string(), auth, body };
                    seen.lock().unwrap().push(one.clone());
                    let (status, value) = answer(&one);
                    let _ = request.respond(tiny_http::Response::from_string(value.to_string()).with_status_code(status));
                }
            });
        }
        Self { url, seen }
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    fn on(&self, path: &str) -> Vec<Seen> {
        self.seen().into_iter().filter(|s| s.path == path).collect()
    }
}

const ENROLL: &str = "/v1/cloud/computer/enroll";
const MACHINE: &str = "/v1/cloud/computer/machine";
const HEARTBEAT: &str = "/v1/cloud/computer/heartbeat";

fn code(fill: char) -> String {
    format!("lfxe_{}", fill.to_string().repeat(43))
}

fn token(fill: char) -> String {
    format!("lfx_{}", fill.to_string().repeat(43))
}

/// A machine with its disk and code file in `dir`, talking to `cloud`, its log kept in `lines`.
fn machine(dir: &Path, cloud: &Cloud, env: &[(&str, &str)], lines: &Arc<Mutex<Vec<String>>>) -> Machine {
    let code_file = dir.join("etc/enroll_code");
    let data = dir.join("data");
    let mut vars = vec![
        ("LOOMFOX_API_URL".to_string(), cloud.url.clone()),
        ("LOOMFOX_ENROLL_CODE_FILE".into(), code_file.display().to_string()),
        ("LOOMFOX_DATA_DIR".into(), data.display().to_string()),
        ("LOOMFOX_ENROLL_WINDOW_SECS".into(), "5".into()),
    ];
    vars.extend(env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let mut config = Config::from_env(|name| vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone())).unwrap();
    config.poll = Duration::from_millis(50);
    config.slow_poll = Duration::from_millis(50);
    let lines = lines.clone();
    Machine::new(config, move |line| lines.lock().unwrap().push(line.to_string()))
}

/// Writes the code the way the provider does: a file only its owner can read.
fn write_code(dir: &Path, code: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir.join("etc")).unwrap();
    let file = dir.join("etc/enroll_code");
    let temp = dir.join("etc/.enroll_code");
    std::fs::write(&temp, format!("{code}\n")).unwrap();
    std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::rename(&temp, &file).unwrap();
}

/// Enrolls with whatever code the stand-in was given as good, once.
fn enrolling(good: String, issued: String) -> impl Fn(&Seen) -> (u16, Value) + Send + Sync {
    let used = Mutex::new(false);
    move |seen| match seen.path.as_str() {
        ENROLL => {
            let body: Value = serde_json::from_str(&seen.body).unwrap();
            let mut used = used.lock().unwrap();
            if body["code"] == good.as_str() && !*used {
                *used = true;
                (200, json!({ "token": issued, "computer_id": "c-1" }))
            } else {
                (401, json!({ "error": "unauthorized" }))
            }
        },
        _ => (200, json!({})),
    }
}

fn never() -> bool {
    false
}

#[test]
fn isolated() {
    loomfox_testenv::assert_isolated();
}

#[test]
fn enrolls_from_the_file_keeps_the_sign_in_private_and_deletes_the_code() {
    let dir = tempfile::tempdir().unwrap();
    let cloud = Cloud::start(enrolling(code('a'), token('t')));
    let lines = Arc::new(Mutex::new(Vec::new()));
    let m = machine(dir.path(), &cloud, &[], &lines);
    write_code(dir.path(), &code('a'));

    let signed_in = m.sign_in(&never).expect("signed in");
    assert_eq!(signed_in, Secret::new(token('t')));
    assert!(!dir.path().join("etc/enroll_code").exists(), "the used code is deleted");
    let saved = m.config.token_file();
    assert_eq!(std::fs::read_to_string(&saved).unwrap(), token('t'));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&saved).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(m.config.machine_dir()).unwrap().permissions().mode() & 0o777, 0o700);
    }
    let enrolls = cloud.on(ENROLL);
    assert_eq!(enrolls.len(), 1);
    assert_eq!(enrolls[0].method, "POST");
    let body: Value = serde_json::from_str(&enrolls[0].body).unwrap();
    assert!(body.get("machine_id").is_none(), "no machine id where none is set: {body}");
    assert!(enrolls[0].auth.is_none());
    let log = lines.lock().unwrap().join("\n");
    assert!(log.contains("enrolled as Cloud computer c-1"), "{log}");
    assert!(!log.contains(&code('a')) && !log.contains(&token('t')), "{log}");
}

#[test]
fn a_code_that_lands_after_boot_is_picked_up() {
    let dir = tempfile::tempdir().unwrap();
    let cloud = Cloud::start(enrolling(code('b'), token('t')));
    let lines = Arc::new(Mutex::new(Vec::new()));
    let m = machine(dir.path(), &cloud, &[], &lines);
    let late = dir.path().to_path_buf();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        write_code(&late, &code('b'));
    });
    assert_eq!(m.sign_in(&never), Some(Secret::new(token('t'))));
    writer.join().unwrap();
    assert!(lines.lock().unwrap().iter().any(|l| l.contains("waiting for an enrollment code")));
    assert_eq!(cloud.on(ENROLL).len(), 1, "nothing is sent before the code is there");
}

#[test]
fn a_refused_code_is_never_sent_again_and_a_new_one_works() {
    let dir = tempfile::tempdir().unwrap();
    let cloud = Cloud::start(enrolling(code('d'), token('t')));
    let lines = Arc::new(Mutex::new(Vec::new()));
    let m = machine(dir.path(), &cloud, &[], &lines);
    write_code(dir.path(), &code('c'));
    let late = dir.path().to_path_buf();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        write_code(&late, &code('d'));
    });
    assert_eq!(m.sign_in(&never), Some(Secret::new(token('t'))));
    writer.join().unwrap();
    let codes: Vec<String> =
        cloud.on(ENROLL).iter().map(|s| serde_json::from_str::<Value>(&s.body).unwrap()["code"].as_str().unwrap().to_string()).collect();
    assert_eq!(codes, vec![code('c'), code('d')], "the refused code went once");
    let log = lines.lock().unwrap().join("\n");
    assert!(log.contains("refused"), "{log}");
    assert!(!log.contains(&code('c')) && !log.contains(&code('d')) && !log.contains(&token('t')), "{log}");
}

#[test]
fn a_malformed_code_is_never_sent() {
    let dir = tempfile::tempdir().unwrap();
    let cloud = Cloud::start(enrolling(code('a'), token('t')));
    let lines = Arc::new(Mutex::new(Vec::new()));
    let m = machine(dir.path(), &cloud, &[], &lines);
    write_code(dir.path(), "not-a-code");
    let stop_at = std::time::Instant::now() + Duration::from_millis(400);
    assert_eq!(m.sign_in(&|| std::time::Instant::now() >= stop_at), None);
    assert!(cloud.seen().is_empty());
}

#[test]
fn a_code_file_others_can_read_or_a_link_is_never_used() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let cloud = Cloud::start(enrolling(code('a'), token('t')));
    let lines = Arc::new(Mutex::new(Vec::new()));
    let m = machine(dir.path(), &cloud, &[], &lines);
    std::fs::create_dir_all(dir.path().join("etc")).unwrap();
    let file = dir.path().join("etc/enroll_code");
    std::fs::write(&file, code('a')).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let stop_at = std::time::Instant::now() + Duration::from_millis(300);
    assert_eq!(m.sign_in(&|| std::time::Instant::now() >= stop_at), None);
    std::fs::remove_file(&file).unwrap();
    let elsewhere = dir.path().join("planted");
    std::fs::write(&elsewhere, code('a')).unwrap();
    std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &file).unwrap();
    let stop_at = std::time::Instant::now() + Duration::from_millis(300);
    assert_eq!(m.sign_in(&|| std::time::Instant::now() >= stop_at), None);
    assert!(cloud.seen().is_empty(), "nothing was sent");
    let log = lines.lock().unwrap().join("\n");
    assert_eq!(log.matches("isn't used").count(), 1, "said once: {log}");
}

#[test]
fn the_settings_code_is_bound_to_the_machine_id() {
    let dir = tempfile::tempdir().unwrap();
    let cloud = Cloud::start(enrolling(code('e'), token('t')));
    let lines = Arc::new(Mutex::new(Vec::new()));
    let env_code = code('e');
    let m = machine(dir.path(), &cloud, &[("LOOMFOX_ENROLL_CODE", &env_code), ("FLY_MACHINE_ID", "m-123")], &lines);
    assert_eq!(m.sign_in(&never), Some(Secret::new(token('t'))));
    let body: Value = serde_json::from_str(&cloud.on(ENROLL)[0].body).unwrap();
    assert_eq!(body, json!({ "code": code('e'), "machine_id": "m-123" }));
    assert!(format!("{:?}", m.config).contains("<hidden>"));
    assert!(!format!("{:?}", m.config).contains(&code('e')));
}

#[test]
fn a_saved_sign_in_is_used_without_enrolling() {
    let dir = tempfile::tempdir().unwrap();
    let cloud = Cloud::start(enrolling(code('a'), token('n')));
    let lines = Arc::new(Mutex::new(Vec::new()));
    let m = machine(dir.path(), &cloud, &[], &lines);
    m.save_token(&Secret::new(token('s'))).unwrap();
    assert_eq!(m.sign_in(&never), Some(Secret::new(token('s'))));
    let checks = cloud.on(MACHINE);
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].method, "GET");
    assert_eq!(checks[0].auth.as_deref(), Some(format!("Bearer {}", token('s')).as_str()));
    assert!(cloud.on(ENROLL).is_empty());
}

#[test]
fn a_revoked_sign_in_is_dropped_and_the_new_code_used() {
    let dir = tempfile::tempdir().unwrap();
    let enroll = enrolling(code('f'), token('n'));
    let cloud = Cloud::start(move |seen| match seen.path.as_str() {
        MACHINE => (401, json!({})),
        _ => enroll(seen),
    });
    let lines = Arc::new(Mutex::new(Vec::new()));
    let env_code = code('f');
    let m = machine(dir.path(), &cloud, &[("LOOMFOX_ENROLL_CODE", &env_code)], &lines);
    m.save_token(&Secret::new(token('s'))).unwrap();
    assert_eq!(m.sign_in(&never), Some(Secret::new(token('n'))));
    assert_eq!(m.load_token(), Some(Secret::new(token('n'))));
}

#[test]
fn a_code_in_the_file_goes_before_the_saved_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let cloud = Cloud::start(enrolling(code('g'), token('n')));
    let lines = Arc::new(Mutex::new(Vec::new()));
    let m = machine(dir.path(), &cloud, &[], &lines);
    m.save_token(&Secret::new(token('s'))).unwrap();
    write_code(dir.path(), &code('g'));
    assert_eq!(m.sign_in(&never), Some(Secret::new(token('n'))));
    assert!(cloud.on(MACHINE).is_empty());
}

#[test]
fn too_many_tries_retries_the_same_code() {
    let dir = tempfile::tempdir().unwrap();
    let tries = Mutex::new(0);
    let cloud = Cloud::start(move |_| {
        let mut tries = tries.lock().unwrap();
        *tries += 1;
        if *tries == 1 { (429, json!({})) } else { (200, json!({ "token": token('t'), "computer_id": "c-1" })) }
    });
    let lines = Arc::new(Mutex::new(Vec::new()));
    let m = machine(dir.path(), &cloud, &[], &lines);
    write_code(dir.path(), &code('h'));
    assert_eq!(m.sign_in(&never), Some(Secret::new(token('t'))));
    assert_eq!(cloud.on(ENROLL).len(), 2);
}

#[test]
fn heartbeats_carry_the_sign_in_and_a_disk_cloud_accepts() {
    let dir = tempfile::tempdir().unwrap();
    let answers = Mutex::new(vec![(403, json!({})), (401, json!({})), (200, json!({})), (200, json!({}))]);
    let cloud = Cloud::start(move |_| answers.lock().unwrap().pop().unwrap());
    let lines = Arc::new(Mutex::new(Vec::new()));
    let m = machine(dir.path(), &cloud, &[], &lines);
    let signed_in = Secret::new(token('t'));
    let busy = Load { cpu_percent: Some(34.04), memory_mb: Some((3360, 8192)) };
    assert_eq!(m.heartbeat(&signed_in, Some(3.25), busy), Beat::Ok);
    assert_eq!(m.heartbeat(&signed_in, Some(900.0), Load { cpu_percent: Some(140.0), memory_mb: Some((9000, 8192)) }), Beat::Ok);
    assert_eq!(m.heartbeat(&signed_in, None, Load::default()), Beat::SignedOut);
    assert_eq!(m.heartbeat(&signed_in, Some(f64::NAN), Load { cpu_percent: Some(f64::NAN), memory_mb: Some((1, 0)) }), Beat::NotUsable);
    let beats = cloud.on(HEARTBEAT);
    let bodies: Vec<Value> = beats.iter().map(|s| serde_json::from_str(&s.body).unwrap()).collect();
    // The field names Cloud reads; values Cloud would drop are clamped here first.
    assert_eq!(
        bodies,
        vec![
            json!({ "disk_used_gb": 3.25, "cpu_percent": 34.0, "memory_used_mb": 3360, "memory_total_mb": 8192 }),
            json!({ "disk_used_gb": 50.0, "cpu_percent": 100.0, "memory_used_mb": 8192, "memory_total_mb": 8192 }),
            json!({}),
            json!({}),
        ]
    );
    assert!(beats.iter().all(|s| s.method == "POST" && s.auth.as_deref() == Some(format!("Bearer {}", token('t')).as_str())));
}

#[test]
fn no_answer_keeps_the_saved_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    // Nothing listens here.
    let gone = Cloud { url: "http://127.0.0.1:9".into(), seen: Arc::default() };
    let lines = Arc::new(Mutex::new(Vec::new()));
    let m = machine(dir.path(), &gone, &[], &lines);
    m.save_token(&Secret::new(token('s'))).unwrap();
    assert_eq!(m.sign_in(&never), Some(Secret::new(token('s'))));
    assert!(m.config.token_file().exists());
    assert!(matches!(m.heartbeat(&Secret::new(token('s')), None, Load::default()), Beat::Failed(_)));
}

#[test]
fn refuses_a_plain_http_cloud() {
    let vars = [("LOOMFOX_API_URL", "http://cloud.example")];
    let config = Config::from_env(|name| vars.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string()));
    assert!(config.is_err());
    assert!(Config::from_env(|_| None).is_err());
}
