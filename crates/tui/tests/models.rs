//! Use isolated processes so the caller's saved model and keys cannot affect setup.
use std::process::Command;

#[test]
fn no_implicit_models_or_unsent_command_history() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("state");
    let cli = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ultron"));
        command
            .current_dir(dir.path())
            .env("ULTRON_HOME", &home)
            .env_remove("ULTRON_MODEL")
            .env("ANTHROPIC_API_KEY", "fixture")
            .env("ANTHROPIC_BASE_URL", "http://127.0.0.1:1")
            .env("OPENAI_API_KEY", "fixture")
            .env("OPENAI_BASE_URL", "http://127.0.0.1:1");
        command
    };

    let output = cli().arg("models").output().unwrap();
    assert!(output.status.success() && output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("No models configured"));
    let output = cli().arg("Do not send").output().unwrap();
    assert!(!output.status.success() && output.stdout.is_empty());
    let hint = String::from_utf8_lossy(&output.stderr);
    assert!(hint.contains("F7") && hint.contains("-m provider:model"));
    assert!(!home.join("history.json").exists());
    assert!(cli().arg("--history").output().unwrap().stdout.is_empty());

    // Saving unrelated preferences must leave the environment fallback usable.
    std::fs::write(home.join("config.json"), r#"{"theme":"amber","model":""}"#).unwrap();
    for output in [
        cli()
            .env("ULTRON_MODEL", "ollama:local")
            .arg("models")
            .output()
            .unwrap(),
        cli()
            .args(["-m", "ollama:local", "models"])
            .output()
            .unwrap(),
    ] {
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            "ollama:local"
        );
    }
    assert!(cli().arg("models").output().unwrap().stdout.is_empty());
}
