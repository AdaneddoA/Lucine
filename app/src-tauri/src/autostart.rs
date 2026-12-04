//! Avvio di Lucine insieme a Windows.
//!
//! Si usa un'attività pianificata "al login" con privilegi massimi: è l'unico modo per partire
//! da soli *e* avere i permessi di amministratore che servono per la RAM, senza che Windows
//! chieda conferma a ogni accensione. L'attività si vede in "Utilità di pianificazione" con il
//! nome `Lucine` e si toglie da qui con l'interruttore.

use std::{os::windows::process::CommandExt, process::Command};

const TASK_NAME: &str = "Lucine";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn schtasks(args: &[&str]) -> Result<std::process::Output, String> {
    Command::new("schtasks").args(args).creation_flags(CREATE_NO_WINDOW).output().map_err(|e| format!("schtasks non eseguibile: {e}"))
}

pub fn is_enabled() -> bool {
    schtasks(&["/Query", "/TN", TASK_NAME]).is_ok_and(|o| o.status.success())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn task_xml(exe: &str, user: &str) -> String {
    let (exe, user) = (xml_escape(exe), xml_escape(user));
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Avvia Lucine (luci RGB) al login, nascosta nella tray.</Description></RegistrationInfo>
  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Enabled>true</Enabled>
  </Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command><Arguments>--minimized</Arguments></Exec></Actions>
</Task>
"#
    )
}

pub fn set_enabled(enable: bool) -> Result<(), String> {
    if !enable {
        if !is_enabled() {
            return Ok(());
        }
        let out = schtasks(&["/Delete", "/TN", TASK_NAME, "/F"])?;
        return if out.status.success() { Ok(()) } else { Err(describe("rimozione dell'avvio automatico", &out)) };
    }

    if cfg!(debug_assertions) {
        return Err("l'avvio automatico si attiva solo nella versione finale di Lucine (questa è la versione di sviluppo)".into());
    }
    if !crate::elevation::is_elevated() {
        return Err("per creare l'avvio automatico serve eseguire Lucine come amministratore".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let user = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").map_err(|e| format!("utente sconosciuto: {e}"))?);
    let xml = task_xml(&exe.to_string_lossy(), &user);

    // schtasks vuole il file in UTF-16 con BOM.
    let mut bytes: Vec<u8> = vec![0xFF, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));
    let path = std::env::temp_dir().join(format!("lucine-task-{}.xml", std::process::id()));
    std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    let result = schtasks(&["/Create", "/TN", TASK_NAME, "/XML", &path.to_string_lossy(), "/F"]);
    if let Err(e) = std::fs::remove_file(&path) {
        tracing::debug!("autostart: file temporaneo non rimosso: {e}");
    }
    let out = result?;
    if out.status.success() {
        tracing::info!("Avvio automatico attivato (attività pianificata \"{TASK_NAME}\", {})", exe.display());
        Ok(())
    } else {
        Err(describe("creazione dell'avvio automatico", &out))
    }
}

fn describe(what: &str, out: &std::process::Output) -> String {
    let text = format!("{} {}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    format!("{what} fallita: {}", text.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_xml_escapes_and_runs_minimized() {
        let xml = task_xml(r"C:\A & B\Lucine.exe", r"PC\Mario <x>");
        assert!(xml.contains("C:\\A &amp; B\\Lucine.exe"));
        assert!(xml.contains("PC\\Mario &lt;x&gt;"));
        assert!(xml.contains("<Arguments>--minimized</Arguments>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
    }
}
