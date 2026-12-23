use std::process::Command;

#[test]
fn interface() {
    for tool in [
        env!("CARGO_BIN_EXE_agent-context"),
        env!("CARGO_BIN_EXE_agent-test-results"),
        env!("CARGO_BIN_EXE_agent-evidence"),
    ] {
        for arg in ["--version", "--help"] {
            let out = Command::new(tool).arg(arg).output().unwrap();
            assert!(out.status.success());
            let text = String::from_utf8(out.stdout).unwrap();
            assert!(text.contains(if arg == "--help" {
                "3 incomplete"
            } else {
                env!("CARGO_PKG_VERSION")
            }));
        }
        let duplicate = Command::new(tool)
            .args(["--brief", "--brief"])
            .output()
            .unwrap();
        assert_eq!(duplicate.status.code(), Some(2));
        assert!(duplicate.stderr.is_empty());
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&duplicate.stdout).unwrap()["status"],
            "invalid"
        );
        let out = Command::new(tool).arg("--invalid-SECRET").output().unwrap();
        assert_eq!(out.status.code(), Some(2));
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["status"], "invalid");
        assert!(!v.to_string().contains("SECRET"));
        assert!(!String::from_utf8_lossy(&out.stderr).contains("SECRET"));
    }
}
