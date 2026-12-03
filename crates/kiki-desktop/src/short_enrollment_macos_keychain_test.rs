use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
};

#[derive(serde::Deserialize)]
struct HostFixture {
    address: SocketAddr,
    code: String,
}

struct FixtureProcess(Child);

impl Drop for FixtureProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct KeychainItem<'a> {
    profile: &'a Profile<'a>,
    keychain: &'a Path,
    owns_item: bool,
}

impl KeychainItem<'_> {
    fn remove(&mut self) -> Result<(), PairingError> {
        if !self.owns_item {
            return Ok(());
        }
        let account =
            std::str::from_utf8(&self.profile.account).map_err(|_| PairingError::Storage)?;
        if self.profile.load()?.is_some() {
            let status = Command::new("/usr/bin/security")
                .arg("delete-generic-password")
                .args(["-a", account, "-s", self.profile.app.namespace()])
                .arg(self.keychain)
                .status()
                .map_err(|_| PairingError::Storage)?;
            if !status.success() {
                eprintln!(
                    "test Keychain cleanup pending for {} / {account}",
                    self.profile.app.namespace()
                );
                return Err(PairingError::Storage);
            }
        }
        if self.profile.load()?.is_some() {
            return Err(PairingError::Storage);
        }
        self.owns_item = false;
        Ok(())
    }
}

impl Drop for KeychainItem<'_> {
    fn drop(&mut self) {
        if self.remove().is_err() {
            let account = std::str::from_utf8(&self.profile.account).unwrap_or("<invalid account>");
            eprintln!(
                "verify test Keychain cleanup for {} / {account}",
                self.profile.app.namespace()
            );
        }
    }
}

#[test]
#[ignore = "requires a specifically approved, unlocked macOS login Keychain"]
fn short_code_candidate_login_keychain() {
    let keychain = PathBuf::from(
        std::env::var_os("KIKI_950_MAC_LOGIN_KEYCHAIN")
            .expect("set the approved login Keychain path"),
    );
    assert!(keychain.is_absolute());
    assert_eq!(
        keychain.file_name().and_then(|name| name.to_str()),
        Some("login.keychain-db")
    );
    assert!(keychain.symlink_metadata().unwrap().file_type().is_file());
    let fixture_executable = std::env::var_os("KIKI_950_GO_FIXTURE").expect("set Go fixture path");

    for app in [AppProfile::Frontend, AppProfile::Integration] {
        let mut process = FixtureProcess(
            Command::new(&fixture_executable)
                .args([
                    "-test.run",
                    "^TestShortCodeInteropHost$",
                    "-test.timeout",
                    "30s",
                ])
                .env("KIKI_950_INTEROP_HOST", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .expect("launch isolated Go fixture"),
        );
        let mut output = BufReader::new(process.0.stdout.take().unwrap());
        let mut line = Zeroizing::new(String::new());
        output.read_line(&mut line).unwrap();
        let fixture: HostFixture = serde_json::from_str(&line).expect("read invitation");
        let code = Zeroizing::new(fixture.code);
        let folder = tempfile::tempdir().unwrap();
        let profile =
            Profile::open(folder.path(), app, true).expect("open isolated desktop profile");
        assert!(profile
            .load()
            .expect("open existing login Keychain")
            .is_none());
        let mut item = KeychainItem {
            profile: &profile,
            keychain: &keychain,
            owns_item: true,
        };

        let device_id = || Ok([95; 16]);
        let mut saved = SavedPairings::default();
        let mut transitions = Vec::new();
        saved
            .pair_from_code(
                fixture.address,
                &code,
                "Fixture device",
                app.label(),
                device_id,
                |state| {
                    profile.save(state, !transitions.is_empty())?;
                    transitions.push((state.staged.is_some(), state.active.is_some()));
                    Ok(())
                },
            )
            .expect("register and store using the product Keychain adapter");
        assert_eq!(transitions, [(true, false), (false, true)]);
        drop(saved);

        let reopened = Profile::open(folder.path(), app, false).expect("reopen desktop profile");
        let mut saved = reopened
            .load()
            .expect("read the production Keychain item")
            .unwrap();
        assert!(saved.staged.is_none());
        let active = saved.active.as_ref().unwrap();
        drop(
            protected_rio::reconnect(fixture.address, active, device_id)
                .expect("reconnect from Keychain data"),
        );
        let before = platform::load(folder.path(), app.namespace(), &profile.account)
            .unwrap()
            .unwrap();

        process.0.stdin.as_mut().unwrap().write_all(&[1]).unwrap();
        let mut next = Zeroizing::new(String::new());
        output.read_line(&mut next).unwrap();
        let next: HostFixture = serde_json::from_str(&next).expect("read fixture second phase");
        let code = Zeroizing::new(next.code);
        let mut wrong = protected_rio::short_enrollment::normalize_code(&code).unwrap();
        wrong[0] = if wrong[0] == b'A' { b'B' } else { b'A' };
        let wrong = std::str::from_utf8(&wrong[..]).unwrap();
        assert_eq!(
            saved.pair_from_code(
                next.address,
                wrong,
                "Fixture device",
                app.label(),
                device_id,
                |_| panic!("failed proof reached native Keychain storage")
            ),
            Err(PairingError::CodeRejected),
        );
        assert!(saved.staged.is_none());
        let after = platform::load(folder.path(), app.namespace(), &profile.account)
            .unwrap()
            .unwrap();
        assert!(before.as_slice() == after.as_slice());
        drop(
            protected_rio::reconnect(fixture.address, saved.active.as_ref().unwrap(), device_id)
                .expect("old Keychain credential still reconnects"),
        );
        process.0.stdin.take().unwrap().write_all(&[2]).unwrap();
        assert!(process.0.wait().unwrap().success());

        item.remove().expect("remove only this test Keychain item");
        assert!(reopened.load().unwrap().is_none());
        eprintln!("{} Keychain create, replace, reload, reconnect, failed-proof preservation and cleanup passed", app.label());
    }
}
