use std::{env, fs, path::PathBuf};

fn main() {
    // Clanker ships public installed-app registration constants in its source.
    // A colocated build can use that same registration without a runtime dependency.
    // Never read a user's profile, credentials, or OAuth tokens.
    let source = "../../../clanker/src/clanker/config/antigravity_auth.py";
    println!("cargo:rerun-if-changed=build.rs");
    let registration = if std::path::Path::new(source).is_file() {
        println!("cargo:rerun-if-changed={source}");
        let text = fs::read_to_string(source).expect("Clanker registration source");
        let literal = |prefix: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(prefix))
                .and_then(|v| v.trim().strip_prefix('"'))
                .and_then(|v| v.strip_suffix('"'))
        };
        if literal("CLIENT_ID = ")
            == Some("1071006060591-tmhssin2h21lcre235vtolojh4g403ep.apps.googleusercontent.com")
        {
            literal("CLIENT_SECRET = ").unwrap_or_default().to_owned()
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("google-registration"), registration).unwrap();
}
