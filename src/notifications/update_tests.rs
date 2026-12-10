use super::self_update_command;
use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

struct UpdateFixture {
    root: PathBuf,
}

impl UpdateFixture {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("test clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "termos-update-test-{}-{nonce}-{}",
            std::process::id(),
            NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .expect("create private test directory");
        let fixture = Self { root };
        let bin = fixture.root.join("bin");
        fs::create_dir(&bin).expect("create test bin directory");
        let curl = bin.join("curl");
        // Only shell builtins: record the request and return a synthetic script.
        // Nothing here contacts a server or invokes the actual installer.
        fs::write(
            &curl,
            "#!/bin/sh\n\
             printf '%s\\n' \"$@\" > \"$TERMOS_TEST_CURL_ARGS\"\n\
             printf '%s\\n' \"$TERMOS_TEST_INSTALLER\"\n\
             exit \"$TERMOS_TEST_CURL_STATUS\"\n",
        )
        .expect("write fake curl");
        fs::set_permissions(&curl, fs::Permissions::from_mode(0o700))
            .expect("make fake curl executable");
        fixture
    }

    fn command(&self, installer: &str, curl_status: u8) -> Command {
        let path = std::env::join_paths([
            self.root.join("bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/bin"),
        ])
        .expect("test PATH");
        let mut command = self_update_command();
        command
            .env_clear()
            .env("PATH", path)
            .env("HOME", &self.root)
            .env("TERMOS_TEST_CURL_ARGS", self.root.join("curl-args"))
            .env("TERMOS_TEST_INSTALLER", installer)
            .env("TERMOS_TEST_CURL_STATUS", curl_status.to_string())
            .env("TERMOS_TEST_MARKER", self.root.join("installer-ran"))
            .env("TERMOS_TEST_INSTALL_ENV", self.root.join("install-env"))
            .current_dir(&self.root);
        command
    }
}

impl Drop for UpdateFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn failed_download_never_executes_partial_installer_output() {
    let fixture = UpdateFixture::new();
    let output = fixture
        .command("printf 'executed\\n' > \"$TERMOS_TEST_MARKER\"", 22)
        .output()
        .expect("run updater with fake curl");

    assert_eq!(output.status.code(), Some(22), "{output:?}");
    assert!(
        !fixture.root.join("installer-ran").exists(),
        "a failed download must never run its partial output"
    );
}

#[test]
fn installer_failure_is_reported_by_the_updater() {
    let fixture = UpdateFixture::new();
    let output = fixture
        .command("printf 'executed\\n' > \"$TERMOS_TEST_MARKER\"; exit 47", 0)
        .output()
        .expect("run updater with failing synthetic installer");

    assert_eq!(output.status.code(), Some(47), "{output:?}");
    assert_eq!(
        fs::read_to_string(fixture.root.join("installer-ran")).expect("installer marker"),
        "executed\n"
    );
}

#[test]
fn fork_installer_receives_the_callers_install_settings() {
    let fixture = UpdateFixture::new();
    let install_dir = fixture.root.join("install directory with spaces/bin");
    let output = fixture
        .command(
            "printf '%s\\n' \"$TERMOS_INSTALL_DIR\" \"$TERMOS_SKIP_VERIFY\" \
             \"$TERMOS_NO_MODIFY_PATH\" > \"$TERMOS_TEST_INSTALL_ENV\"",
            0,
        )
        .env("TERMOS_INSTALL_DIR", &install_dir)
        .env("TERMOS_SKIP_VERIFY", "1")
        .env("TERMOS_NO_MODIFY_PATH", "1")
        .output()
        .expect("run updater with successful synthetic installer");

    assert!(output.status.success(), "{output:?}");
    let args = fs::read_to_string(fixture.root.join("curl-args")).expect("recorded curl args");
    assert_eq!(
        args.lines().collect::<Vec<_>>(),
        [
            "--proto",
            "=https",
            "--tlsv1.2",
            "-fsSL",
            "https://raw.githubusercontent.com/mhosseinab/termos/main/install.sh",
        ]
    );
    assert_eq!(
        fs::read_to_string(fixture.root.join("install-env")).expect("recorded installer env"),
        format!("{}\n1\n1\n", install_dir.display())
    );
}
