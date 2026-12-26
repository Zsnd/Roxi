use super::*;
#[test]
fn external_ca_path_cannot_select_a_sibling_with_the_same_name() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let yaml = dir.path().join("demo.yaml");
    fs::write(dir.path().join("ca.crt"), "fixture")?;
    for bad in [
        "../prod/ca.crt",
        r"D:\prod\ca.crt",
        r"\\server\prod\ca.crt",
        r"sub\ca.crt",
        r"ca.crt:hidden.crt",
    ] {
        assert!(read_ca(&yaml, bad).is_err(), "{bad}");
    }
    assert!(read_ca(&yaml, "./ca.crt").is_ok());
    Ok(())
}

#[test]
fn rejects_pem_wrapping_invalid_certificate_bytes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("client.yaml");
    fs::write(&path, "server: demo.test\nauth: demo\ntls:\n  ca: ca.crt\n")?;
    fs::write(
        dir.path().join("ca.crt"),
        "-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----\n",
    )?;
    assert!(read_yaml(&path).is_err());
    Ok(())
}

#[test]
fn native_config_with_default_port_and_custom_ca() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let yaml = dir.path().join("demo.yaml");
    fs::write(
        dir.path().join("server.crt"),
        include_str!("../../tests/fixtures/test-ca.pem"),
    )?;
    fs::write(
        &yaml,
        "server: demo.test\nauth: login\ntls:\n  ca: server.crt\n  sni: domain.test\n  insecure: true\nbandwidth:\n  up: 20 mbps\n  down: 100 mbps\n",
    )?;
    let server = read_yaml(&yaml)?;
    let settings = crate::model::Settings {
        server: Some(server),
        ..Default::default()
    }
    .normalized()?;
    let saved = settings.server.unwrap();
    assert_eq!(saved.port, 443);
    assert_eq!(saved.down, "100 Mbps");
    assert!(saved.ca_pem.starts_with("-----BEGIN CERTIFICATE-----"));
    Ok(())
}
#[test]
fn minimal_hy2_yaml_and_tls_policy() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("server.yaml");
    fs::write(&cfg,"server: example.org\nauth: abc\nbandwidth:\n  up: 25 Mbps\nhttp:\n  listen: 127.0.0.1:1234\n").unwrap();
    let s = read_yaml(&cfg).unwrap();
    assert_eq!(s.port, 443);
    assert_eq!(s.up, "25 Mbps");
    for invalid in [
        "tls:\n  insecure: true\n",
        "tls:\n  pinSHA256: xxx\n",
        "tls:\n  ca: ../unknown.crt\n",
        "tls: [oops",
    ] {
        fs::write(
            &cfg,
            format!("server: example.org\nauth: secret\n{invalid}"),
        )
        .unwrap();
        assert!(
            !read_yaml(&cfg)
                .err()
                .unwrap()
                .to_string()
                .contains("secret")
        );
    }
}

#[test]
fn absolute_ca_must_point_to_the_selected_local_yaml_directory() -> Result<()> {
    let local = tempfile::tempdir()?;
    let other = tempfile::tempdir()?;
    let yaml = local.path().join("node.yaml");
    let ca = local.path().join("证书.crt");
    fs::write(&ca, "fixture")?;
    let external = other.path().join("证书.crt");
    fs::write(&external, "other")?;
    assert_eq!(read_ca(&yaml, ca.to_str().unwrap())?, "fixture");
    assert_eq!(
        read_ca(&yaml, &ca.to_string_lossy().replace('\\', "/"))?,
        "fixture"
    );
    assert!(read_ca(&yaml, external.to_str().unwrap()).is_err());
    assert!(read_ca(&yaml, &format!("{}:ads.crt", ca.display())).is_err());
    assert!(read_ca(&yaml, local.path().join("a/../证书.crt").to_str().unwrap()).is_err());
    Ok(())
}
