fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    // obs.dll is loaded at the first call into it, so that the program can start without it and download it.
    libobs_bootstrapper::build::emit_windows_obs_delay_load();
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico");
    res.set("ProductName", "LuxReplay");
    res.set("FileDescription", "LuxReplay");
    res.compile().expect("could not add the icon");
    sensors();
}

/// The overlay's helper, with the C# compiler that is part of Windows. The result goes into the exe.
fn sensors() {
    println!("cargo:rerun-if-changed=sensors/Sensors.cs");
    let out = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("LuxReplaySensors.exe");
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| "C:/Windows".into());
    let done = std::process::Command::new(format!("{windows}/Microsoft.NET/Framework64/v4.0.30319/csc.exe"))
        .args(["-nologo", "-optimize+", "-target:winexe", "-platform:x64", "-win32icon:assets\\icon.ico"])
        .arg(format!("-out:{}", out.display()))
        .arg("sensors\\Sensors.cs")
        .output()
        .expect("the C# compiler of the .NET Framework is missing");
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stdout));
}
