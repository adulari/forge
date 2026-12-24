# Forge — documentación en español

[English README](README.md) · [Inicio rápido](docs/quickstart.es.md) · [Certificación Windows](docs/releases/windows-shell-qualification.es.md)

Forge es un agente de programación de código abierto escrito en Rust, agnóstico al modelo y al proveedor. Puede utilizar proveedores compatibles con OpenAI, modelos locales y bridges de suscripciones compatibles; permite trabajar desde terminal, sesiones no interactivas y las superficies remotas documentadas en el [README original](README.md).

Este fork mantiene las mejoras de selección de modelos y herramientas, persistencia de preferencias y las correcciones de contrato de turno y permisos de Windows. Para el alcance exacto, la instalación verificable y los resultados de esta revisión consulta la [certificación Windows](docs/releases/windows-shell-qualification.es.md). La documentación técnica upstream completa permanece disponible en inglés: aquí se incluye la guía de usuario en español y la documentación bilingüe de los cambios certificados.

## Instalación

Para la distribución oficial upstream:

**Linux/macOS**
```bash
curl -fsSL https://raw.githubusercontent.com/Adulari/forge/main/install.sh | sh
```

**Windows PowerShell**
```powershell
irm https://raw.githubusercontent.com/Adulari/forge/main/install.ps1 | iex
```

Revisa los instaladores antes de ejecutarlos. Los releases oficiales no necesariamente contienen las modificaciones del fork. Para la revisión certificada de Forge 2.31.0 para Windows x64, sigue las [instrucciones de instalación OneShot, verificación y compilación desde código fuente](docs/releases/windows-shell-qualification.es.md). No se necesita Go para ejecutar Forge; cada proyecto requiere sus propias herramientas de desarrollo.

## Configuración y uso

```powershell
forge --version
forge doctor
forge setup
forge chat --mode auto
```

- `forge setup` inicia el asistente de configuración.
- `forge models` muestra los modelos disponibles; `/model` permite elegir un modelo dentro de la sesión interactiva.
- `forge run --model <proveedor::modelo> --mode auto "<tarea>"` inicia una tarea no interactiva con un modelo explícito.
- `forge mcp list` muestra servidores MCP y estado de conexión.
- `forge board --all` permite supervisar las sesiones conocidas por el daemon.
- `forge skill install owner/repo` instala skills desde un repositorio compatible.

Las claves se configuran con los mecanismos de autenticación de Forge; no las pegues en archivos públicos ni en registros de diagnóstico.

## Permisos y funcionamiento de shell

El modo Auto permite acciones que el intermediario de permisos determina seguras; los comandos verdaderamente riesgosos o desconocidos pueden pedir aprobación. Los contratos explícitos de solo lectura y las denegaciones de seguridad se mantienen. El arreglo de Windows reconoce la consulta nativa `ver` sin argumentos dentro de cadenas seguras, evitando la dependencia innecesaria del clasificador auxiliar. No es un bypass general.

Si usas Codex Desktop y falla un MCP `node_repl` después de una actualización, revisa su registro en la configuración global de Forge: [diagnóstico detallado en español](docs/releases/windows-shell-qualification.es.md#uso-y-diagnóstico). La reparación es local a esa configuración, no automática en el binario.

## Última revisión Windows certificada

| Hito | Resultado |
|---|---|
| GitHub Actions | PASS |
| Compilación Windows x64 | PASS |
| Instalación local | PASS |
| Certificación funcional de shell Auto (Qwen 3.8 27B y GPT-OSS 120B) | PASS |

[Run oficial del fork #50575170434](https://github.com/Trochez/forge/actions/runs/50575170434) · [Alcance, reproducción y evidencia](docs/releases/windows-shell-qualification.es.md).

## Documentación

| Tema | Español | English |
|---|---|---|
| Inicio y solución de problemas | [Guía rápida](docs/quickstart.es.md) | [Quick setup](docs/quickstart.md) |
| Shell, permisos, contrato de turno, MCP y certificación | [Guía técnica del fork](docs/releases/windows-shell-qualification.es.md) | [Qualification guide](docs/releases/windows-shell-qualification.md) |
| Contrato de turno | [Explicación](docs/features/turn-contract.es.md) | [Turn contract](docs/features/turn-contract.md) |
| Persistencia del último modelo y visualización al iniciar | [Guía en español](docs/features/remembered-model.es.md) | [Remembered model](docs/features/remembered-model.md) |
| Historial de cambios del fork | [Notas de revisión](docs/releases/windows-shell-qualification.es.md) | [Changelog](CHANGELOG.md) |
| Referencia completa y especificaciones upstream | [Índice original (inglés)](README.md#documentation) | [Documentation index](README.md#documentation) |

## Delegación de subagentes con modelos independientes (rama experimental)

La rama `feat/subagent-model-routing` amplía `spawn_agents` para aceptar el campo opcional
`model` en **cada** subagente, sin cambiar el modelo del agente director. Ejemplo:

```json
{
  "agents": [
    {"task": "Implementar", "model": "omniroute::martllm/openai/gpt-oss-120b"},
    {"task": "Revisar", "model": "omniroute::martllm/qwen/qwen-3-8-27b"}
  ]
}
```

La selección explícita tiene prioridad sobre el modelo del tipo de agente y sobre
la selección heredada del director. Se aplica una selección estricta sin fallback
hacia otro modelo. Las delegaciones que omiten `model` mantienen su comportamiento
anterior. Un identificador vacío, no cualificado o con tipo incorrecto es rechazado
antes de iniciar el lote. La validación cubre el formato, **no** confirma que el
proveedor tenga disponible el modelo; esto requiere una prueba de inferencia.

**Estado:** implementación en rama de desarrollo; todavía no certificada mediante
compilación y pruebas automatizadas. No está incorporada al ejecutable Windows
2.31.0 previamente instalado.

[Documentación técnica en inglés](docs/features/subagent-orchestration.md).

## Contribución y licencia

Consulta [CONTRIBUTING.md](CONTRIBUTING.md) para el proceso de desarrollo, pruebas y contribuciones. El proyecto original y este fork mantienen la licencia [AGPL-3.0](LICENSE). La documentación de esta revisión no altera los créditos ni la autoría de upstream.
