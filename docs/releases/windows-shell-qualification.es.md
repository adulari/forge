# Certificación de shell Windows y contrato de turno (Forge 2.31.0)

[English](windows-shell-qualification.md) · [Inicio rápido](../quickstart.es.md) · [Fork](https://github.com/Trochez/forge)

## Cambios realizados

- La inferencia del contrato de turno reconoce las directivas por límites de palabra completos. El texto incidental de una solicitud de implementación ya no activa los falsos positivos de solo lectura cubiertos por la regresión. Se respetan las solicitudes explícitas de solo lectura, las rutas protegidas y el sistema de permisos existente.
- En modo Auto de Windows, el comando integrado de CMD `ver`, sin argumentos y sin distinguir mayúsculas, se reconoce como seguro tras los controles de riesgo existentes. Una cadena segura como `echo MARKER>>probe.txt && type probe.txt && ver` no requiere el clasificador auxiliar únicamente por `ver`. Los ejecutables con rutas, comandos desconocidos, operaciones riesgosas y denegaciones configuradas o integradas siguen sujetos al control normal.
- La certificación Windows ejecuta el intermediario de permisos público mediante una prueba de integración Rust independiente, sin compilar fixtures de pruebas unitarias exclusivos de Unix. Se mantienen las regresiones unitarias Linux y la aceptación del ejecutable sin proveedor real.
- También se corrigió una ruta obsoleta de `node_repl.exe` de Codex Desktop en la configuración MCP global de una instalación Windows. Fue una **reparación local de configuración**, no una función nueva del binario ni detección automática de futuras versiones. Consulta la sección de diagnóstico.

## Revisión certificada y evidencia

| Control | Resultado |
|---|---|
| GitHub Actions (regresión Linux y certificación Windows) | PASS |
| Compilación release Windows x64 con dependencias bloqueadas | PASS |
| Regresión nativa de permisos Windows Auto | PASS |
| Aceptación offline del ejecutable | PASS |
| Instalación local y coincidencia SHA-256 | PASS |
| Pruebas reales de shell Auto con Qwen 3.8 27B y GPT-OSS 120B | PASS (2/2) |

- Commit de código: `be0e86d353e8cb5d8e2a6f42414b9281eefae6a6`
- Commit del workflow: `dc5e57082d8009bcd7adfce16a63ed45b2d1bdd8`
- [GitHub Actions #50575170434](https://github.com/Trochez/forge/actions/runs/50575170434)
- Artefacto: `forge-windows-x64-turn-contract-be0e86d` (artefacto CI, **no** es un release upstream; expiración registrada 2027-01-19)
- SHA-256 del ejecutable: `7ef04046f7bc6dfeab44eb2e961def2c2c0634132e9406305cf2ead8982fe2cf`
- Versión: `forge 2.31.0`. El número de versión solo no distingue esta compilación.

Las pruebas reales se realizaron en dos sesiones nuevas, no interactivas, con `--mode auto` y modelos explícitos `omniroute::martllm/qwen/qwen-3-8-27b` y `omniroute::martllm/openai/gpt-oss-120b`. Cada modelo ejecutó exactamente una cadena nativa de escritura, lectura y versión; código de salida 0, cero denegaciones de permisos y un único marcador verificado independientemente por SHA-256. Las sesiones duraron 6,578 s y 5,549 s respectivamente (no constituyen SLA). La reparación MCP reconectó los tres servidores configurados. Se certifica el comportamiento probado, no todos los comandos, proveedores, modelos ni máquinas.

## Instalar o actualizar en Windows

Para releases oficiales usa el [instalador normal](../../README.md#install). Ese instalador sigue el repositorio upstream y puede no incluir las mejoras de este fork. Para reproducir la compilación certificada usa el artefacto fijado o compila el commit de código.

**Instalación Windows x64 existente:** se requiere GitHub CLI (`gh.exe`, autenticado al repositorio), PowerShell 5.1+, un `forge.exe` existente, espacio en disco y cerrar las sesiones de Forge. El OneShot fijado también ejecuta las dos pruebas con proveedores que requieren credenciales y pueden generar consumo: configura los modelos OmniRoute anteriores para obtener ambos PASS. Si falla una prueba real, no se revierte una instalación verificada; la certificación queda fallida. El instalador respalda el binario previo, verifica procedencia y checksum de CI y conserva la configuración. Desde PowerShell:

```powershell
$ref = 'f9a058bf669607433552d59c2201837bde11c4d8'
$blob = '2015e8e7275356d6f11226d296cb1671075a75b5'
$j = gh.exe api "repos/Trochez/forge/contents/scripts/ci/install-turn-contract-windows-auto.ps1?ref=$ref" | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or $j.sha -ne $blob) { throw 'Installer source mismatch' }
$script = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($j.content))
# Cambia esta ruta por la carpeta de tu forge.exe existente.
& ([ScriptBlock]::Create($script)) -InstallDir "$env:LOCALAPPDATA\Programs\forge"
```

Para una instalación nueva, instala Forge normalmente primero o compila el fork. Ajusta la carpeta si tu binario está en otra ubicación. Revisa el [código del instalador fijado](https://github.com/Trochez/forge/blob/f9a058bf669607433552d59c2201837bde11c4d8/scripts/ci/install-turn-contract-windows-auto.ps1) antes de ejecutarlo. Si expira el artefacto, no lo sustituyas por otro sin certificar: compila el código o utiliza una ejecución certificada nueva con su propio manifiesto. El OneShot genera `installation-receipt.json` (solo instalación) y `live-certification.json` (veredicto final de modelos) dentro de su carpeta de preparación. Conserva el binario anterior para revertir; cierra Forge antes de restaurarlo.

**Compilar desde código fuente** (requiere Rust y Git; Go no es necesario para ejecutar ni compilar Forge):

```powershell
git clone https://github.com/Trochez/forge.git
cd forge
git checkout be0e86d353e8cb5d8e2a6f42414b9281eefae6a6
cargo build --locked --release --bin forge
cargo test --locked --release -p forge-agent-core --test windows_auto_permissions
.\target\release\forge.exe --version
```

Una compilación local no es necesariamente idéntica byte por byte al artefacto CI: el toolchain y entorno pueden variar. Las regresiones Linux se reproducen con `cargo test --locked -p forge-agent-core --lib turn_contract`. Consulta el [workflow fijado](https://github.com/Trochez/forge/blob/dc5e57082d8009bcd7adfce16a63ed45b2d1bdd8/.github/workflows/turn-contract-windows.yml) para la certificación completa.

## Uso y diagnóstico

- Inicia sesiones nuevas con `forge chat --mode auto`; no hace falta recuperar una sesión previa. Usa `forge run --model <proveedor::modelo> --mode auto "<tarea>"` en modo no interactivo. Un proyecto que sí utilice Go, Git, npm u otros programas necesita sus propias dependencias; no son requisitos del shell de Forge.
- Si una herramienta parece bloqueada, verifica `forge doctor` y `forge mcp list`. Una denegación del clasificador de permisos es distinta de un fallo de lanzamiento de proceso o del contrato de solo lectura. En Auto no interactivo, los comandos realmente desconocidos o riesgosos pueden necesitar aprobación; ejecuta interactivamente o revisa una regla permisiva específica. No desactives globalmente las verificaciones.
- En Windows el shell nativo predeterminado es CMD, no PowerShell; una configuración personalizada puede usar otro. Emplea la sintaxis correspondiente. Durante el diagnóstico puedes separar comandos simples, pero no repitas escrituras a ciegas.
- Si falla `node_repl` tras actualizar Codex Desktop, inspecciona su comando localmente con `forge mcp get node_repl` (no publiques configuración ni credenciales). El archivo MCP global suele estar en `%APPDATA%\forge\forge\config\mcp.toml`; un workspace confiable puede sobreescribir servidores con `.forge/mcp.toml`. Localiza el paquete de escritorio instalado:
```powershell
Get-AppxPackage -Name OpenAI.Codex | ForEach-Object {
    $candidate = Join-Path $_.InstallLocation 'app\resources\cua_node\bin\node_repl.exe'
    if (Test-Path -LiteralPath $candidate) { $candidate }
}
```
  Si existe un único candidato válido y el registro de Forge apunta a una versión obsoleta, respalda la configuración pertinente y actualiza solo ese comando, conservando el escape TOML, argumentos y entorno. No modifiques otros clientes, desactives MCP ni cambies las políticas. Verifica con `forge mcp list` y `forge mcp tools node_repl`. Solo aplica si tu instalación usa ese servidor MCP de Codex Desktop.
- Conserva las instrucciones explícitas de solo lectura y las protecciones existentes. Consulta [contrato de turno](../features/turn-contract.md) y [reglas de permisos](../features/fix-permission-rules.md) (inglés).

## Documentación relacionada

[Inicio rápido](../quickstart.es.md) · [README en español](../../README.es.md) · [Especificación de shell (inglés)](../features/shell-tool.md) · [Incidencias conocidas (inglés)](../known-issues.md) · [English](windows-shell-qualification.md)
