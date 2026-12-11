use std::{env, path::PathBuf, process::Command};

fn main() {
    assert_eq!(
        env::var("CARGO_CFG_TARGET_OS").as_deref(),
        Ok("macos"),
        "DBZed currently requires macOS for Keychain support."
    );
    println!("cargo:rerun-if-changed=native/dbzed.c");
    println!("cargo:rerun-if-env-changed=MYSQL_CONFIG");

    let mysql_config = env::var_os("MYSQL_CONFIG").unwrap_or_else(|| {
        if std::path::Path::new("/usr/local/mysql/bin/mysql_config").is_file() {
            "/usr/local/mysql/bin/mysql_config".into()
        } else {
            "mysql_config".into()
        }
    });
    let mysql_directory = |argument: &str| {
        let output = Command::new(&mysql_config)
            .arg(argument)
            .output()
            .expect("Install the Oracle MySQL client or set MYSQL_CONFIG to its mysql_config.");
        assert!(
            output.status.success(),
            "mysql_config failed for {argument}"
        );
        String::from_utf8(output.stdout)
            .expect("mysql_config must return UTF-8")
            .trim()
            .to_owned()
    };
    let include_directory = mysql_directory("--variable=pkgincludedir");
    let library_directory = mysql_directory("--variable=pkglibdir");

    let output_directory = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let object_file = output_directory.join("dbzed.o");
    let status = Command::new("clang")
        .args([
            "-std=c11",
            "-O2",
            "-Wall",
            "-Wextra",
            "-Wno-deprecated-declarations",
            "-I",
        ])
        .arg(include_directory)
        .args(["-c", "native/dbzed.c", "-o"])
        .arg(&object_file)
        .status()
        .expect("Install the Xcode Command Line Tools to compile the native MySQL bridge.");
    assert!(status.success(), "The native MySQL bridge did not compile.");
    let status = Command::new("ar")
        .arg("crs")
        .arg(output_directory.join("libdbzed_native.a"))
        .arg(object_file)
        .status()
        .expect("Run ar to archive the native MySQL bridge.");
    assert!(
        status.success(),
        "The native MySQL bridge could not be archived."
    );

    println!(
        "cargo:rustc-link-search=native={}",
        output_directory.display()
    );
    println!("cargo:rustc-link-lib=static=dbzed_native");
    println!("cargo:rustc-link-search=native={library_directory}");
    println!("cargo:rustc-link-lib=dylib=mysqlclient");
    println!("cargo:rustc-link-arg=-Wl,-rpath,{library_directory}");
    println!("cargo:rustc-link-lib=framework=Security");
    println!("cargo:rustc-link-lib=framework=CoreFoundation");
}
