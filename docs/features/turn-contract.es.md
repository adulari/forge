# Contrato de turno: cuándo una solicitud activa solo lectura

[English](turn-contract.md) · [Certificación Windows del fork](../releases/windows-shell-qualification.es.md)

Un turno puede incluir un contrato de sistema de solo lectura, planificación o implementación obligatoria. El contrato de solo lectura impide las escrituras y el shell de efectos secundarios del turno. Un falso positivo convierte una solicitud de cambio en un diagnóstico sin implementación.

## Regla

Solo se interpreta como solo lectura cuando la solicitud lo expresa de manera explícita y la prohibición afecta al árbol completo. Si hay duda, no se infiere solo lectura; siguen aplicándose los permisos y las restricciones de rutas.

| Solo lectura | Restricción de una solicitud de cambio |
|---|---|
| `Do not edit anything.` | `Do not modify anything under logs/ or data/.` |
| `Don't change any files.` | `Do not edit the existing tests.` |
| `Read-only: inspect the parser.` | `Read-only files: data/, logs/.` |
| `Explain how it works. Don't change the code.` | `Update the docs. Don't touch the code.` |
| `Don't edit files yet.` | `Don't edit anything except CHANGELOG.md.` |

El clasificador analiza prohibiciones, objetos universales, listas, rutas, calificadores que reducen el alcance y la intención del resto de la solicitud. Las directivas inglesas se comparan por límites completos de palabra para evitar coincidencias incidentales. La frase `read-only` debe abrir una oración y no actuar solo como calificativo. Un mensaje entre agentes no reduce los permisos de la sesión receptora.

Los ejemplos se mantienen en inglés porque corresponden a las frases de las pruebas originales; esta traducción no implica que todas las construcciones de todos los idiomas estén reconocidas por el clasificador.

## Verificación

El código está en `crates/forge-core/src/turn_contract/read_only.rs` y la lógica de prohibiciones en su módulo `prohibition.rs`. La suite `cargo test --locked -p forge-agent-core --lib turn_contract` cubre instrucciones explícitas, restricciones de rutas, solicitudes de implementación y entradas alteradas.

La revisión del fork fue certificada en [GitHub Actions #50575170434](https://github.com/Trochez/forge/actions/runs/50575170434) y en pruebas reales de shell Windows con ambos modelos. No se desactivó el contrato ni el control de permisos. La [guía técnica bilingüe](../releases/windows-shell-qualification.es.md) detalla resultados, instalación y alcance.
