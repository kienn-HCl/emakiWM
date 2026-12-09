//! spawn: 設定の `startup` とキーバインドの `spawn` でプログラムを起動する。
//!
//! まず CreateProcessW で直接起動し、それで起動できないもの (App Paths にだけ登録された
//! 名前・URL・文書・管理者権限が要るプログラムなど) だけ ShellExecuteW に任せる。
//! ShellExecuteW はしばらく使わないでいると 1 秒以上戻らないことがあり、呼んでいる
//! ウィンドウ管理のスレッドもその間止まるので、普段は通さない。

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    CreateProcessW, CREATE_NEW_CONSOLE, PROCESS_INFORMATION, STARTUPINFOW,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, SW_SHOWDEFAULT};

pub fn spawn(cmd: &str) {
    let Some((prog, args)) = emakiwm_core::cmdline::split_program(cmd) else {
        tracing::warn!("spawn \"{cmd}\" を解釈できません (引用符が閉じていない等)");
        return;
    };

    match create_process(prog, args) {
        Ok(()) => {
            tracing::info!("spawn: {cmd}");
            return;
        }
        Err(e) => {
            tracing::debug!(
                "spawn \"{cmd}\": CreateProcessW で起動できない ({e})。ShellExecuteW に任せる"
            );
        }
    }
    shell_execute(cmd, prog, args);
}

/// プログラムを直接起動する。拡張子がなければ .exe を補い、PATH などから探す
/// (CreateProcessW の規則)。コンソールのプログラムには ShellExecuteW と同じく
/// 新しいコンソールを持たせる。
fn create_process(prog: &str, args: &str) -> windows::core::Result<()> {
    let mut line = format!("\"{prog}\"");
    if !args.is_empty() {
        line.push(' ');
        line.push_str(args);
    }
    let mut line_w: Vec<u16> = line.encode_utf16().chain(std::iter::once(0)).collect();
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR(line_w.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NEW_CONSOLE,
            None,
            PCWSTR::null(),
            &startup,
            &mut info,
        )?;
        // キー操作から起動したウィンドウが前面に出られるように (できなくても害はない)
        let _ = AllowSetForegroundWindow(info.dwProcessId);
        let _ = CloseHandle(info.hThread);
        let _ = CloseHandle(info.hProcess);
    }
    Ok(())
}

fn shell_execute(cmd: &str, prog: &str, args: &str) {
    let prog_w: Vec<u16> = prog.encode_utf16().chain(std::iter::once(0)).collect();
    let args_w: Vec<u16> = args.encode_utf16().chain(std::iter::once(0)).collect();

    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR::null(),
            PCWSTR(prog_w.as_ptr()),
            if args.is_empty() {
                PCWSTR::null()
            } else {
                PCWSTR(args_w.as_ptr())
            },
            PCWSTR::null(),
            SW_SHOWDEFAULT,
        )
    };

    if result.0 as isize > 32 {
        tracing::info!("spawn: {cmd} (ShellExecuteW)");
    } else {
        tracing::warn!(
            "spawn \"{cmd}\" failed (ShellExecuteW={})",
            result.0 as isize
        );
    }
}
