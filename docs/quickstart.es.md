# Forge — Guía de inicio rápido

[English](quickstart.md) · [README en español](../README.es.md)

## 1. Instalar

Linux/macOS:
```bash
curl -fsSL https://raw.githubusercontent.com/Adulari/forge/main/install.sh | sh
```
Windows PowerShell:
```powershell
irm https://raw.githubusercontent.com/Adulari/forge/main/install.ps1 | iex
```
Alternativas: Scoop (`scoop bucket add forge https://github.com/Adulari/forge`, `scoop install forge/forge`), Homebrew (`brew tap Adulari/forge https://github.com/Adulari/forge`, `brew install Adulari/forge/forge`), Cargo (`cargo install forge-agent`). Revisa el instalador antes de ejecutarlo. Estos canales siguen las publicaciones upstream. Para la compilación corregida de Windows del fork utiliza la [guía de instalación certificada](releases/windows-shell-qualification.es.md#instalar-o-actualizar-en-windows).
```bash
forge --version
forge doctor
forge setup
```
El asistente de configuración requiere una terminal interactiva. Para autenticación no interactiva consulta `forge auth --help`.

## 2. Conectar un proveedor

Forge admite múltiples proveedores, bridges y modelos locales. Usa el asistente o `forge auth <proveedor>`, y consulta `forge provider --help` para registrar un endpoint compatible con OpenAI (como OmniRoute). Comprueba modelos con `forge models`. Las ofertas gratuitas, precios y disponibilidad pueden cambiar; consulta las condiciones de cada proveedor.

Ejemplos de autenticación: `forge auth groq`, `forge auth nvidia`, `forge auth gemini`. Los bridges de Claude/Codex requieren sus propias credenciales o suscripciones; usa `forge setup`. Puedes probar localmente sin credenciales con el proveedor simulado:

```bash
forge run --mock "hello"
```

## 3. Crear la primera sesión

Desde la carpeta de tu proyecto:

```bash
forge chat --mode auto
```

Escribe una solicitud concreta, por ejemplo: «Explica la arquitectura» o «Añade validación al formulario y ejecuta sus pruebas». Usa `/model` para elegir modelo, `/` para la paleta, Escape para cancelar una tarea y Ctrl+O para el visor de actividad. `forge chat --inline` permite una vista en el scrollback de la terminal.

Cuando Forge solicite autorización, revisa el comando. Las teclas `y`, `n`, `a` y `s` permiten respectivamente autorizar una vez, denegar, guardar una regla de autorización o autorizar para la sesión. No concedas reglas amplias a acciones desconocidas. Los requisitos de solo lectura explícitos siguen vigentes.

## 4. Ejecutar una tarea no interactiva

```bash
forge run "add input validation to the registration form"
forge run --mode auto "write unit tests for the payment service"
```

Para elegir un modelo concreto usa `--model <proveedor::modelo>`; para ver progreso interactivo añade `--tui`. Los comandos desconocidos o riesgosos pueden requerir autorización y ser denegados si no existe un usuario conectado al proceso. Consulta el [diagnóstico de Auto](releases/windows-shell-qualification.es.md#uso-y-diagnóstico).

## 5. Supervisar y ampliar

| Acción | Comando |
|---|---|
| Ver sesiones por proyecto | `forge board` |
| Ver sesiones de todos los proyectos | `forge board --all` |
| Ver modelos y salud de enrutamiento | `forge models --probe` |
| Mantener un objetivo persistente | `/goal <objetivo>` |
| Orquestar varias tareas | `/workflow <objetivo>` |
| Programar tarea periódica | `forge schedule add "<tarea>" --every 30m` |
| Importar skills Claude Code | `forge import claude` |
| Ver MCP | `forge mcp list` |
| Importar MCP | `forge mcp import` |
| Exportar configuración | `forge migrate export ./bundle` |

## 6. Diagnóstico

- **Forge no se reconoce:** comprueba dónde está el ejecutable y añade su carpeta al PATH de usuario. En Linux/macOS la instalación normal utiliza `~/.local/bin`; en Windows la instalación oficial utiliza `%LOCALAPPDATA%\Programs\forge`.
- **No hay modelos o falla el proveedor:** ejecuta `forge doctor`, revisa autenticación, endpoint y disponibilidad. No publiques credenciales ni archivos de configuración completos.
- **Shell bloqueado:** distingue un fallo del proceso de una denegación de permisos y de un contrato de solo lectura. El shell de Windows usa CMD de forma predeterminada; no es necesario Go salvo que el proyecto lo requiera.
- **node_repl obsoleto:** si actualizaste Codex Desktop, revisa únicamente su ruta en la configuración de Forge; haz copia de seguridad y verifica todos tus servidores MCP.
- **Necesitas el arreglo del fork:** [instalación, evidencia y limitaciones Windows](releases/windows-shell-qualification.es.md).

Para funciones avanzadas consulta el [README y la documentación upstream en inglés](../README.md#documentation). Para contribuir consulta [CONTRIBUTING.md](../CONTRIBUTING.md).
