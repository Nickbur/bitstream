//! A scratch registry key for tests of the code that writes the user's
//! registry (the Explorer menu, the file associations): the code writes its
//! real layout under a key of this test run, which is deleted at the end, so
//! no test touches the user's own entries.

use crate::config::APP_NAME;
use winreg::RegKey;
use winreg::enums::HKEY_CURRENT_USER;

pub struct Scratch {
    path: String,
    pub root: RegKey,
}

impl Scratch {
    /// `HKEY_CURRENT_USER\Software\<app>-test-<pid>-<name>`, empty: directly
    /// under Software, so deleting it leaves no parent behind.
    pub fn new(name: &str) -> Scratch {
        let path = format!(r"Software\{APP_NAME}-test-{}-{name}", std::process::id());
        let user = RegKey::predef(HKEY_CURRENT_USER);
        let _ = user.delete_subkey_all(&path);
        let (root, _) = user.create_subkey(&path).expect("a scratch registry key");
        Scratch { path, root }
    }

    /// How many keys sit directly under the scratch key.
    pub fn subkeys(&self) -> u32 {
        self.root.query_info().expect("the scratch key").sub_keys
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(&self.path);
    }
}
