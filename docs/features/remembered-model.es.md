# Recordar el modelo seleccionado

Cuando aceptas una selección local mediante el selector interactivo o `/model proveedor::modelo`, Forge guarda la preferencia en su base de datos. Al ejecutar `forge` o `forge chat` de nuevo, incluso desde otro directorio, una sesión nueva reutiliza el último modelo seleccionado.

La interfaz de terminal muestra desde el inicio el modelo efectivo restaurado, antes del primer turno. Este estado procede de la sesión construida: no depende de pasar `--model`. El indicador no escribe otra preferencia global.

Una sesión reanudada conserva su modelo histórico, incluso si era Mesh. Un `--model` explícito tiene prioridad únicamente para la sesión actual; no sustituye la preferencia global. `/new` consulta la preferencia vigente. Volver a Mesh también es una selección que Forge recuerda.

La preferencia local se almacena independientemente del historial y de las credenciales. Las instalaciones nuevas empiezan sin preferencia hasta que seleccionas un modelo. Las sesiones que usan diferentes bases de datos mantienen preferencias independientes.

El modelo guardado no garantiza disponibilidad del proveedor ni omite restricciones, permisos o hooks. Una selección rechazada, un fallo de proveedor, un cambio en una sesión hija o un cambio desde un SDK remoto no deben sobrescribir la preferencia local.
