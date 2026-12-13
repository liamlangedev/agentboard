//! The default model must be the same wherever AgentBoard is started from. The real omp (no model call,
//! no login) reads `<cwd>/.omp/config.yml` as a project layer for a plain `config get`, so a board started
//! from a project directory used to resolve another model than one started elsewhere.
//!
//! This test changes the process directory and environment, so it is the only test of this binary. It
//! never touches the user's omp configuration: the agent directory is a scratch directory.

use agentboard_core::{omp, Config};

#[test]
fn the_default_model_comes_from_the_global_layer_whatever_the_current_directory_holds() {
    let Ok(bin) = omp::resolve_binary(&Config::default()) else {
        eprintln!("SKIPPED: omp is not installed");
        return;
    };
    let d = tempfile::tempdir().unwrap();
    let agent = d.path().join("agent");
    let project = d.path().join("project");
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::create_dir_all(project.join(".omp")).unwrap();
    std::fs::write(agent.join("config.yml"), "modelRoles:\n  default: global-provider/global-model:medium\n").unwrap();
    std::fs::write(project.join(".omp/config.yml"), "modelRoles:\n  default: project-provider/project-model:high\n").unwrap();
    // SAFETY: the only test in this process; nothing else reads the environment concurrently.
    unsafe {
        std::env::set_var("PI_CODING_AGENT_DIR", &agent);
        std::env::set_var("HOME", d.path());
    }
    let mut cfg = Config::default();
    cfg.omp.binary = Some(bin.clone());
    std::env::set_current_dir(&project).unwrap();
    // the plain query shows what the old code saw from this directory
    let plain = std::process::Command::new(&bin).args(["config", "get", "modelRoles", "--json"]).output().unwrap();
    assert!(String::from_utf8_lossy(&plain.stdout).contains("project-model"), "premise: omp's project layer wins in this directory: {}", String::from_utf8_lossy(&plain.stdout));
    assert_eq!(omp::omp_default_model(&cfg).as_deref(), Some("global-provider/global-model:medium"));
    assert_eq!(omp::effective_model(&cfg, None).unwrap(), "global-provider/global-model:medium");
    std::env::set_current_dir(d.path()).unwrap();
    assert_eq!(omp::omp_default_model(&cfg).as_deref(), Some("global-provider/global-model:medium"), "the same value from every directory");
    // without a global default there is none (a project layer never supplies one)
    std::fs::write(agent.join("config.yml"), "startup:\n  quiet: true\n").unwrap();
    std::env::set_current_dir(&project).unwrap();
    assert_eq!(omp::omp_default_model(&cfg), None);
}
