use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::PathBuf;

use revers_environments::{ErrorKind, LaunchKind, LaunchRequest, ProfileConfig, ProfileReview, Target, prepare};
use serde_json::json;

use super::bridge::BridgeFixture;

pub(super) fn verify() {
    let provider = BridgeFixture::new("normal");
    let declaration = provider.declaration();
    let config = || ProfileConfig::from_json(&declaration.to_string()).expect("Parse the approved Bridge fixture profile");
    let profile = ProfileReview::new(config()).unwrap().trust().unwrap();
    let restored = ProfileReview::new(config()).unwrap().restore(profile.trust_stamp()).unwrap();
    assert!(!provider.hello_marker().exists(), "Trust and restore must not invoke the provider");

    let mut with_hook = declaration.clone();
    with_hook["backend"]["host_command"] = json!("invalid fixture value");
    assert_eq!(ProfileConfig::from_json(&with_hook.to_string()).unwrap_err().kind, ErrorKind::InvalidProfile);
    let project = tempfile::Builder::new().prefix("revers-provider-profiles-").tempdir().unwrap();
    let target = project.path().join("selected.exe");
    fs::write(&target, b"selected executable bytes").unwrap();
    fs::write(project.path().join("excluded.txt"), b"unselected fixture bytes").unwrap();
    let request = LaunchRequest {
        kind: LaunchKind::Run, gui: false, root: project.path().to_owned(), files: vec!["selected.exe".into()],
        target: Target::Program { path: "selected.exe".into() }, cwd: PathBuf::new(), args: Vec::new(),
    };
    let nested_provider = project.path().join("untrusted-project-provider.exe");
    fs::copy(provider.executable(), &nested_provider).unwrap();
    let mut nested = provider.declaration();
    nested["backend"]["executable"] = json!(nested_provider);
    let nested = ProfileReview::new(ProfileConfig::from_json(&nested.to_string()).unwrap()).unwrap().trust().unwrap();
    assert_eq!(prepare(&nested, request.clone()).unwrap_err().kind, ErrorKind::InvalidInput);
    let mut unselected = request.clone();
    unselected.files.clear();
    assert_eq!(prepare(&restored, unselected).unwrap_err().kind, ErrorKind::InvalidInput);
    let mut traversing = request.clone();
    traversing.files.push("../outside.txt".into());
    assert_eq!(prepare(&restored, traversing).unwrap_err().kind, ErrorKind::InvalidInput);

    let staged = prepare(&restored, request).expect("Prepare the approved input only");
    assert!(provider.hello_marker().exists(), "Only launch preparation should probe this fixture");
    assert_eq!(staged.summary().files, vec![fs::canonicalize(&target).unwrap()]);
    fs::write(&target, b"edited outside the snapshot").unwrap();
    let mut bytes = Vec::new();
    staged.open_target_snapshot().unwrap().read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"selected executable bytes");
    let error = staged.approve().start().err().expect("Reject the changed original before starting a session");
    assert_eq!(error.kind, ErrorKind::InvalidInput);
    assert!(!provider.prepare_marker().exists(), "No create or attach may occur after original input changed");

    OpenOptions::new().append(true).open(provider.executable()).unwrap().write_all(b"changed-digest-fixture").unwrap();
    let error = ProfileReview::new(config()).unwrap().restore(profile.trust_stamp()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::UntrustedExecutable);
    println!("A1–A2 host-only: trust/restore, allowed profile fields, selection, staged bytes and changed-source refusal");
}
