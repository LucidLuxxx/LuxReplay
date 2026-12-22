//! "Start with Windows": a Task Scheduler entry that launches LuxReplay at sign-in and whenever
//! the workstation is unlocked (which also covers waking from sleep when Windows asks for your
//! password). The task is created/removed with the built-in `schtasks.exe` from an XML
//! definition. The XML builder is plain code so it can be unit tested.

pub const TASK_NAME: &str = "LuxReplay";

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// Task definition. `with_unlock = false` gives the sign-in-only fallback.
pub fn build_xml(exe: &str, work_dir: &str, user: &str, with_unlock: bool) -> String {
    let exe = xml_escape(exe);
    let dir = xml_escape(work_dir);
    let user = xml_escape(user);
    let unlock = if with_unlock {
        format!(
            r#"    <SessionStateChangeTrigger>
      <Enabled>true</Enabled>
      <StateChange>SessionUnlock</StateChange>
      <UserId>{user}</UserId>
    </SessionStateChangeTrigger>
"#
        )
    } else {
        String::new()
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Starts LuxReplay (instant replay recorder) when you sign in or unlock your PC.</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
      <Delay>PT5S</Delay>
    </LogonTrigger>
{unlock}  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>--autostart</Arguments>
      <WorkingDirectory>{dir}</WorkingDirectory>
    </Exec>
  </Actions>
</Task>
"#
    )
}

/// schtasks wants UTF-16 (with a byte-order mark) to match the declaration in the XML.
pub fn to_utf16_bom(xml: &str) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFE];
    for u in xml.encode_utf16() {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

/// The `<Command>` path out of the XML that `schtasks /Query /XML` prints.
pub fn command_from_xml(xml: &str) -> Option<String> {
    let start = xml.find("<Command>")? + "<Command>".len();
    let end = xml[start..].find("</Command>")? + start;
    Some(
        xml[start..end]
            .trim()
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&"),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub enabled: bool,
    /// The entry exists but launches a different copy of the exe than the one running now.
    pub stale: bool,
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn schtasks(args: &[&str]) -> std::io::Result<std::process::Output> {
        Command::new("schtasks.exe").args(args).creation_flags(CREATE_NO_WINDOW).output()
    }

    fn text(o: &std::process::Output) -> String {
        let mut s = String::from_utf8_lossy(&o.stdout).trim().to_string();
        let e = String::from_utf8_lossy(&o.stderr).trim().to_string();
        if !e.is_empty() {
            if !s.is_empty() {
                s.push(' ');
            }
            s.push_str(&e);
        }
        s
    }

    pub fn status() -> Status {
        let Ok(out) = schtasks(&["/Query", "/TN", TASK_NAME, "/XML"]) else {
            return Status { enabled: false, stale: false };
        };
        if !out.status.success() {
            return Status { enabled: false, stale: false };
        }
        let xml = String::from_utf8_lossy(&out.stdout).to_string();
        let here = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let stale = match command_from_xml(&xml) {
            Some(cmd) => !cmd.eq_ignore_ascii_case(&here) && cmd.is_ascii() && here.is_ascii(),
            None => false,
        };
        Status { enabled: true, stale }
    }

    fn create(with_unlock: bool) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let dir = exe.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let user = format!(
            "{}\\{}",
            std::env::var("USERDOMAIN").unwrap_or_default(),
            std::env::var("USERNAME").unwrap_or_default()
        );
        let xml = build_xml(&exe.to_string_lossy(), &dir, &user, with_unlock);
        let tmp = std::env::temp_dir().join("luxreplay-task.xml");
        std::fs::write(&tmp, to_utf16_bom(&xml)).map_err(|e| e.to_string())?;
        let res = schtasks(&["/Create", "/TN", TASK_NAME, "/XML", &tmp.to_string_lossy(), "/F"]);
        let _ = std::fs::remove_file(&tmp);
        let out = res.map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(text(&out))
        }
    }

    /// Turn the startup entry on (creating or refreshing it) or off. Returns a message to show.
    pub fn set(enabled: bool) -> Result<String, String> {
        if !enabled {
            let out = schtasks(&["/Delete", "/TN", TASK_NAME, "/F"]).map_err(|e| e.to_string())?;
            return if out.status.success() || !status().enabled {
                Ok("LuxReplay will no longer start automatically.".into())
            } else {
                Err(text(&out))
            };
        }
        match create(true) {
            Ok(()) => Ok("LuxReplay will start when you sign in and when you unlock your PC.".into()),
            Err(first) => match create(false) {
                Ok(()) => Ok(format!(
                    "LuxReplay will start when you sign in. (The unlock trigger couldn't be added: {first})"
                )),
                Err(second) => Err(format!("{second}")),
            },
        }
    }
}

#[cfg(windows)]
pub use win::{set, status};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_has_both_triggers_and_normal_priority() {
        let x = build_xml(r"C:\Tools\LuxReplay.exe", r"C:\Tools", r"PC\Lux", true);
        assert!(x.contains("<LogonTrigger>") && x.contains("<StateChange>SessionUnlock</StateChange>"));
        assert!(x.contains("<Command>C:\\Tools\\LuxReplay.exe</Command>"));
        assert!(x.contains("<Arguments>--autostart</Arguments>"));
        assert!(x.contains("<Priority>4</Priority>")); // 4 = normal; LuxReplay lowers its own CPU priority after it starts (config: cpu_priority)
        assert!(x.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>")); // default would kill it after 3 days
        assert!(x.contains("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>"));
        assert_eq!(x.matches("PC\\Lux").count(), 3); // logon trigger, unlock trigger, principal
    }

    #[test]
    fn fallback_xml_has_no_unlock_trigger() {
        let x = build_xml(r"C:\a.exe", r"C:\", r"PC\Lux", false);
        assert!(x.contains("<LogonTrigger>") && !x.contains("SessionUnlock"));
    }

    #[test]
    fn special_characters_are_escaped_and_round_trip() {
        let exe = r"C:\Games & Tools\<Lux>'s\LuxReplay.exe";
        let x = build_xml(exe, r"C:\Games & Tools", r"PC\Lux", true);
        assert!(!x.contains("Games & Tools"));
        assert_eq!(command_from_xml(&x).as_deref(), Some(exe));
    }

    #[test]
    fn utf16_has_bom_and_two_bytes_per_char() {
        let b = to_utf16_bom("A\u{e9}");
        assert_eq!(b, vec![0xFF, 0xFE, 0x41, 0x00, 0xE9, 0x00]);
    }

    #[test]
    fn command_parsing_handles_missing_tag() {
        assert_eq!(command_from_xml("<Task></Task>"), None);
        assert_eq!(command_from_xml("<Command> C:\\x.exe </Command>").as_deref(), Some("C:\\x.exe"));
    }
}
