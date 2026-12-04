/// Manifest della versione finale: Lucine si apre sempre con i permessi di amministratore, che
/// servono per la RAM (driver PawnIO). Nello sviluppo (`tauri dev`) non si applica, altrimenti
/// il comando di sviluppo non potrebbe avviare il programma.
const RELEASE_MANIFEST: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*" />
    </dependentAssembly>
  </dependency>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}" />
    </application>
  </compatibility>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="requireAdministrator" uiAccess="false" />
      </requestedPrivileges>
    </security>
  </trustInfo>
</assembly>
"#;

fn main() {
    let mut attributes = tauri_build::Attributes::new();
    if std::env::var("PROFILE").is_ok_and(|p| p == "release") {
        attributes = attributes.windows_attributes(tauri_build::WindowsAttributes::new().app_manifest(RELEASE_MANIFEST));
    }
    if let Err(e) = tauri_build::try_build(attributes) {
        panic!("tauri-build non è riuscito: {e:#}");
    }
}
