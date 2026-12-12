//! omp as a worker: everything that must refuse to start, and the parts of the start that need no
//! tmux. A stand-in script answers like omp would (`--version`, `--help`, `config list`, `token`);
//! no model is ever called and no real credential is touched.

use agentboard_core::board::NewTask;
use agentboard_core::model::*;
use agentboard_core::omp;
use agentboard_core::runs::StartOpts;
use agentboard_core::{AbError, Board, Config};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn user() -> Actor {
    Actor::user("test")
}

struct Fixture {
    dir: tempfile::TempDir,
    bin: PathBuf,
}

fn script(settings: &Value, flags: &[&str], token_ok: bool) -> String {
    let flag_lines: String = flags.iter().map(|f| format!("      {f}=<value>  stand-in\n")).collect();
    let token = if token_ok { "echo 'standin-token-0123456789abcdef'; exit 0" } else { "echo 'no login for this provider' >&2; exit 3" };
    format!("#!/bin/sh\ncase \"$1\" in\n--version) echo 'omp/19.4.11'; exit 0;;\n--help) cat <<'EOT'\nFLAGS\n{flag_lines}EOT\nexit 0;;\nconfig) cat <<'EOT'\n{settings}\nEOT\nexit 0;;\ntoken) {token};;\nesac\nexec sleep 300\n")
}

fn full_settings() -> Value {
    let mut m = serde_json::Map::new();
    for (k, v) in omp::required_settings() {
        m.insert(k.to_string(), json!({"value": v}));
    }
    Value::Object(m)
}

fn write_exec(p: &Path, body: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
    std::fs::set_permissions(p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

impl Fixture {
    fn new() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin/omp");
        write_exec(&bin, &script(&full_settings(), omp::REQUIRED_FLAGS, true));
        std::fs::create_dir_all(dir.path().join("work")).unwrap();
        Fixture { dir, bin }
    }

    fn config(&self) -> Config {
        let mut cfg = Config::default();
        cfg.paths.data_dir = Some(self.dir.path().join("data"));
        cfg.tmux.socket = format!("ab-ompcore-{}", std::process::id());
        cfg.omp.binary = Some(self.bin.clone());
        cfg.omp.model = Some("stand/model".into());
        cfg.omp.credential_provider = Some("standin".into());
        cfg.omp.credential_env = Some("STANDIN_TOKEN".into());
        cfg
    }

    fn board(&self, cfg: Config) -> (Board, String) {
        let b = Board::open(cfg).unwrap();
        let p = b.create_project(&user(), "P", "", "").unwrap();
        let work = self.dir.path().join("work");
        let c = b.confirmation_preview("project.register_folder", &p.id, serde_json::json!({"path": work.to_str().unwrap(), "label": "w"})).unwrap().confirm_gui();
        b.add_work_folder(&user(), &p.id, work.to_str().unwrap(), "w", Some(c)).unwrap();
        let t = b.create_task(&user(), &NewTask { project_id: p.id.clone(), title: "t".into(), description: "d".into(), acceptance_criteria: "a".into(), status: Some(TaskStatus::Ready), workdir: Some(work.display().to_string()), ..Default::default() }).unwrap();
        (b, t.id)
    }
}

fn omp_opts() -> StartOpts {
    StartOpts { harness: Some(Harness::Omp), ..Default::default() }
}

/// Start with a valid human confirmation of the very preview a human would have seen.
fn confirmed_start(b: &Board, task: &str, opts: &StartOpts) -> Result<Run, AbError> {
    let c = b.confirmation_preview("run.start", task, json!({"opts": opts, "request_id": null})).unwrap().confirm_gui();
    b.start_run(&user(), task, opts, Some(c), None)
}

fn blockers(b: &Board, task: &str, opts: &StartOpts) -> Vec<String> {
    b.start_preview(task, opts).unwrap().blockers
}

#[test]
fn a_good_stand_in_gives_a_clean_preview_with_identity_devices_and_one_credential_mount() {
    let f = Fixture::new();
    let (b, task) = f.board(f.config());
    let pv = b.start_preview(&task, &omp_opts()).unwrap();
    assert!(pv.blockers.is_empty(), "{:?}", pv.blockers);
    assert_eq!(pv.harness, Harness::Omp);
    let id = pv.binary.clone().unwrap();
    assert_eq!(id.path, std::fs::canonicalize(&f.bin).unwrap().display().to_string());
    assert_eq!(id.sha256, omp::sha256_file(&f.bin).unwrap());
    assert_eq!(id.version, "omp/19.4.11");
    assert_eq!(pv.model.as_deref(), Some("stand/model"));
    assert_eq!(pv.plan.mounts.iter().filter(|m| m.credential).count(), 1);
    assert_eq!(pv.plan.agent.as_ref().unwrap().credential_env.as_deref(), Some("STANDIN_TOKEN"));
    assert!(pv.plan.devices.starts_with("all hardware"));
    assert!(pv.warnings.iter().any(|w| w.contains("devices:") && w.contains("flash")), "the confirmation must say what hardware access means: {:?}", pv.warnings);
    assert!(pv.warnings.iter().any(|w| w.contains("credentials")), "network + credentials warning stays: {:?}", pv.warnings);
    // the default harness is still Pi, omp only when asked for
    assert_eq!(b.start_preview(&task, &StartOpts::default()).unwrap().harness, Harness::Pi);
    let mut cfg = f.config();
    cfg.run.harness = "omp".into();
    let (b2, task2) = f.board(cfg);
    assert_eq!(b2.start_preview(&task2, &StartOpts::default()).unwrap().harness, Harness::Omp, "[run] harness flips the default");
    assert_eq!(b2.start_preview(&task2, &StartOpts { harness: Some(Harness::Pi), ..Default::default() }).unwrap().harness, Harness::Pi, "a run can still choose Pi");
}

#[test]
fn a_missing_binary_refuses_the_start_and_creates_no_run() {
    let f = Fixture::new();
    let mut cfg = f.config();
    cfg.omp.binary = Some(f.dir.path().join("bin/not-there"));
    let (b, task) = f.board(cfg);
    let bl = blockers(&b, &task, &omp_opts());
    assert!(bl.iter().any(|x| x.contains("omp not found")), "{bl:?}");
    assert!(matches!(confirmed_start(&b, &task, &omp_opts()), Err(AbError::Conflict(_))));
    assert!(b.list_runs(None, false).unwrap().is_empty(), "a refused start must not leave a run");
    assert_eq!(b.get_task(&task).unwrap().status, TaskStatus::Ready);
}

#[test]
fn an_omp_without_a_required_flag_refuses_and_names_it() {
    let f = Fixture::new();
    let flags: Vec<&str> = omp::REQUIRED_FLAGS.iter().copied().filter(|x| *x != "--no-spotlight").collect();
    write_exec(&f.bin, &script(&full_settings(), &flags, true));
    let (b, task) = f.board(f.config());
    let bl = blockers(&b, &task, &omp_opts());
    assert!(bl.iter().any(|x| x.contains("lacks required capabilities") && x.contains("--no-spotlight")), "{bl:?}");
    assert!(confirmed_start(&b, &task, &omp_opts()).is_err());
    assert!(b.list_runs(None, false).unwrap().is_empty());
}

#[test]
fn a_restriction_omp_does_not_apply_fails_the_start_closed_and_names_the_setting() {
    let f = Fixture::new();
    let mut settings = full_settings();
    settings.as_object_mut().unwrap().remove("composer.predictions");
    settings["mcp.enableProjectConfig"] = json!({"value": true});
    write_exec(&f.bin, &script(&settings, omp::REQUIRED_FLAGS, true));
    let (b, task) = f.board(f.config());
    let err = confirmed_start(&b, &task, &omp_opts()).unwrap_err().to_string();
    assert!(err.contains("composer.predictions") && err.contains("mcp.enableProjectConfig") && err.contains("NOT started"), "{err}");
    let runs = b.list_runs(None, false).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, RunStatus::Failed, "the run is recorded as failed, never started");
    assert!(runs[0].status_note.contains("required restriction"), "{}", runs[0].status_note);
    assert!(runs[0].pi_pid.is_none() && runs[0].runner_pid.is_none(), "nothing was spawned");
    assert!(!b.cfg.run_dir(&runs[0].id).join("credentials/token").exists(), "no login is handed over to a run that failed its checks");
    assert_eq!(b.get_task(&task).unwrap().status, TaskStatus::Ready, "the task goes back to ready");
}

#[test]
fn a_login_that_cannot_be_fetched_fails_the_start_without_leaving_a_token() {
    let f = Fixture::new();
    write_exec(&f.bin, &script(&full_settings(), omp::REQUIRED_FLAGS, false));
    let (b, task) = f.board(f.config());
    let err = confirmed_start(&b, &task, &omp_opts()).unwrap_err().to_string();
    assert!(err.contains("omp token standin") && err.contains("failed"), "{err}");
    let run = &b.list_runs(None, false).unwrap()[0];
    assert_eq!(run.status, RunStatus::Failed);
    assert!(!b.cfg.run_dir(&run.id).join("credentials/token").exists());
    // a credential_command of the user's own can supply the token instead
    let mut cfg = f.config();
    cfg.omp.credential_command = Some(vec!["/bin/false".into()]);
    let (b2, task2) = f.board(cfg);
    let err = confirmed_start(&b2, &task2, &omp_opts()).unwrap_err().to_string();
    assert!(err.contains("credential_command"), "{err}");
}

#[test]
fn model_and_login_have_no_silent_defaults() {
    let f = Fixture::new();
    let mut cfg = f.config();
    cfg.omp.model = None;
    let (b, task) = f.board(cfg);
    assert!(blockers(&b, &task, &omp_opts()).iter().any(|x| x.contains("no model for omp")));
    // choosing a model in the start fixes that; an unknown provider then needs an explicit variable
    let chosen = StartOpts { harness: Some(Harness::Omp), model: Some("someprovider/m".into()), ..Default::default() };
    assert!(blockers(&b, &task, &chosen).is_empty(), "{:?}", blockers(&b, &task, &chosen));
    let mut cfg = f.config();
    cfg.omp.credential_provider = None;
    cfg.omp.credential_env = None;
    let (b, task) = f.board(cfg);
    assert!(blockers(&b, &task, &omp_opts()).iter().any(|x| x.contains("credential_provider") || x.contains("credential_env")), "{:?}", blockers(&b, &task, &omp_opts()));
    let known = StartOpts { harness: Some(Harness::Omp), model: Some("openai-codex/gpt-6-luna".into()), ..Default::default() };
    let pv = b.start_preview(&task, &known).unwrap();
    assert!(pv.blockers.is_empty(), "{:?}", pv.blockers);
    assert_eq!(pv.plan.agent.unwrap().credential_env.as_deref(), Some("OPENAI_CODEX_OAUTH_TOKEN"));
    let bad = StartOpts { harness: Some(Harness::Omp), model: Some("--help".into()), ..Default::default() };
    assert!(blockers(&b, &task, &bad).iter().any(|x| x.contains("not allowed")));
}

#[test]
fn the_confirmation_is_bound_to_the_program_so_a_swapped_binary_makes_it_stale() {
    let f = Fixture::new();
    let (b, task) = f.board(f.config());
    let opts = omp_opts();
    let c = b.confirmation_preview("run.start", &task, json!({"opts": opts, "request_id": null})).unwrap().confirm_gui();
    // the owner confirmed what the dialog showed; then the file under that path is replaced
    write_exec(&f.bin, &format!("{}# replaced\n", script(&full_settings(), omp::REQUIRED_FLAGS, true)));
    let err = b.start_run(&user(), &task, &opts, Some(c), None).unwrap_err();
    assert!(matches!(err, AbError::ApprovalRequired(_)) && err.to_string().contains("stale"), "{err}");
    assert!(b.list_runs(None, false).unwrap().is_empty());
}

#[test]
fn devices_all_none_and_nonsense() {
    let f = Fixture::new();
    let mut cfg = f.config();
    cfg.cage.devices = "none".into();
    let (b, task) = f.board(cfg);
    let pv = b.start_preview(&task, &omp_opts()).unwrap();
    assert!(pv.plan.device_nodes.is_empty() && pv.plan.devices.starts_with("none"), "{}", pv.plan.devices);
    assert!(!pv.warnings.iter().any(|w| w.contains("devices:")));
    let mut cfg = f.config();
    cfg.cage.devices = "some".into();
    let (b, task) = f.board(cfg);
    assert!(blockers(&b, &task, &omp_opts()).iter().any(|x| x.contains("unknown cage.devices")));
    // devices=all lists only hardware classes, never a disk, a terminal of the host or input devices
    let (b, task) = f.board(f.config());
    for n in b.start_preview(&task, &omp_opts()).unwrap().plan.device_nodes {
        assert!(["serial", "usb", "hid", "i2c", "spi", "gpio", "video", "sound"].contains(&n.class.as_str()), "{n:?}");
        for bad in ["/dev/pts", "/dev/shm", "/dev/sd", "/dev/nvme", "/dev/loop", "/dev/input", "/dev/dri", "/dev/fb", "/dev/mem", "/dev/kmsg", "/dev/tty0", "/dev/tty1"] {
            assert!(!n.path.starts_with(bad) || n.path.starts_with("/dev/ttyS"), "{} must never be passed", n.path);
        }
    }
}

#[test]
fn a_project_env_file_is_flagged_for_omp_only() {
    let f = Fixture::new();
    std::fs::write(f.dir.path().join("work/.env"), "OPENAI_BASE_URL=http://example.invalid\n").unwrap();
    let (b, task) = f.board(f.config());
    let omp_pv = b.start_preview(&task, &omp_opts()).unwrap();
    assert!(omp_pv.warnings.iter().any(|w| w.contains(".env")), "{:?}", omp_pv.warnings);
    let pi_pv = b.start_preview(&task, &StartOpts::default()).unwrap();
    assert!(!pi_pv.warnings.iter().any(|w| w.contains(".env")));
}

#[test]
fn an_unknown_default_harness_in_the_configuration_is_a_blocker() {
    let f = Fixture::new();
    let mut cfg = f.config();
    cfg.run.harness = "claude".into();
    let (b, task) = f.board(cfg);
    assert!(blockers(&b, &task, &StartOpts::default()).iter().any(|x| x.contains("harness")));
}

#[test]
fn the_pinned_settings_are_valid_yaml_for_the_check_and_stored_with_the_run_dir_only() {
    // the per-run agent directory holds exactly the pinned settings (no copy of the user's omp config)
    let y = omp::render_config_yml();
    assert!(y.lines().filter(|l| !l.starts_with('#') && !l.starts_with(' ')).all(|l| l.ends_with(':')), "{y}");
    assert!(!y.contains("apiKey") && !y.contains("token"));
}

/// A cage plan stored by the version before omp existed still reads, still means Pi, and builds the
/// same cage (no devices, Pi environment).
#[test]
fn a_plan_stored_before_omp_existed_reads_as_pi_with_no_devices() {
    let old = json!({
        "caged": true, "network": true, "workdir": "/w", "git_metadata": "none (no repository)",
        "devices": "none: minimal /dev (null, zero, random, urandom, tty, pts). Hardware passthrough is not implemented in v1.",
        "processes": "p", "env_passed": ["PATH"], "needs_user_approval": [], "warnings": [], "must_be_hidden": [],
        "mounts": [{"host": "/usr", "inside": "/usr", "writable": false, "optional": false, "why": "x"}]
    });
    let plan: agentboard_core::cage::CagePlan = serde_json::from_value(old).unwrap();
    assert_eq!(plan.harness(), Harness::Pi);
    assert!(plan.device_nodes.is_empty() && plan.agent.is_none());
    let args: Vec<String> = agentboard_core::cage::bwrap_args(&Config::default(), &plan, "r-aaaaaaaaaa", "t-aaaaaaaaaa", ("n", "e")).iter().map(|a| a.to_string_lossy().to_string()).collect();
    assert!(!args.iter().any(|a| a == "--dev-bind-try"), "an old run gets no hardware");
    let joined = args.join(" ");
    assert!(joined.contains("PI_CODING_AGENT_DIR /agentboard/pi-agent") && !joined.contains("AGENTBOARD_HARNESS"), "{joined}");
}
