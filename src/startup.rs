//! Starting with Windows, and running as administrator.
//!
//! A normal start is a value under the Run key. Admin rights come from a scheduled
//! task with "run with highest privileges", which starts SnapSet elevated without a
//! UAC prompt. The task has a logon trigger only when SnapSet should also start with
//! Windows; otherwise a normal launch just runs the task and steps aside.
//! Creating or deleting the task needs admin rights once.

use std::os::windows::process::CommandExt;
use std::process::Command;

use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{HSTRING, w};

use crate::util::{self, APP};

const TASK: &str = "SnapSet";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy)]
pub struct State {
    pub startup: bool,
    pub admin: bool,
}

pub fn state() -> State {
    let task = Command::new("schtasks").args(["/Query", "/TN", TASK, "/XML"]).creation_flags(NO_WINDOW).output();
    match task {
        Ok(o) if o.status.success() => {
            State { startup: String::from_utf8_lossy(&o.stdout).contains("LogonTrigger"), admin: true }
        }
        _ => State { startup: util::reg_get_str(RUN_KEY, APP).is_some(), admin: false },
    }
}

/// Makes the current state match. Returns false if the user said no to UAC or a change failed.
pub fn apply(owner: HWND, want: &State) -> bool {
    if want.admin {
        if !create_task(owner, want.startup) {
            return false;
        }
        util::reg_delete_value(RUN_KEY, APP);
        return true;
    }
    if state().admin && !schtasks(owner, &format!("/Delete /TN {TASK} /F")) {
        return false;
    }
    if want.startup {
        util::reg_set_str(RUN_KEY, APP, &util::quote(&util::exe_path()))
    } else {
        util::reg_delete_value(RUN_KEY, APP);
        true
    }
}

fn create_task(owner: HWND, at_logon: bool) -> bool {
    let xml = std::env::temp_dir().join("snapset-task.xml");
    // schtasks wants UTF-16 with a BOM
    let mut bytes = vec![0xFF, 0xFE];
    for u in task_xml(at_logon).encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    if std::fs::write(&xml, bytes).is_err() {
        return false;
    }
    let ok = schtasks(owner, &format!("/Create /TN {TASK} /XML {} /F", util::quote(&xml.to_string_lossy())));
    let _ = std::fs::remove_file(xml);
    ok
}

/// Starts the task, which runs a new admin copy of SnapSet without a UAC prompt.
pub fn run_now() -> bool {
    Command::new("schtasks")
        .args(["/Run", "/TN", TASK])
        .creation_flags(NO_WINDOW)
        .output()
        .is_ok_and(|o| o.status.success())
}

fn schtasks(owner: HWND, args: &str) -> bool {
    if crate::wins::we_are_admin() {
        return Command::new("schtasks")
            .raw_arg(args)
            .creation_flags(NO_WINDOW)
            .output()
            .is_ok_and(|o| o.status.success());
    }
    let args = HSTRING::from(args);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        hwnd: owner,
        lpVerb: w!("runas"),
        lpFile: w!("schtasks.exe"),
        lpParameters: windows::core::PCWSTR(args.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        if ShellExecuteExW(&mut sei).is_err() || sei.hProcess.is_invalid() {
            return false;
        }
        WaitForSingleObject(sei.hProcess, INFINITE);
        let mut code = 1;
        let _ = GetExitCodeProcess(sei.hProcess, &mut code);
        let _ = CloseHandle(sei.hProcess);
        code == 0
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn task_xml(at_logon: bool) -> String {
    let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
        (Ok(d), Ok(u)) => format!("{d}\\{u}"),
        (_, Ok(u)) => u,
        _ => String::new(),
    };
    let user = xml_escape(&user);
    let exe = xml_escape(&util::exe_path());
    let trigger = if at_logon {
        format!("<LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger>")
    } else {
        String::new()
    };
    // ExecutionTimeLimit PT0S: tasks are stopped after 3 days by default.
    // The battery settings would otherwise keep it from starting on a laptop.
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Runs SnapSet as administrator so it can move admin windows too.</Description></RegistrationInfo>
  <Triggers>{trigger}</Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command></Exec></Actions>
</Task>
"#
    )
}
