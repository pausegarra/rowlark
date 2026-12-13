---
name: rowlark-mcp
description: Usar siempre que una tarea requiera acceder a datos de bases de datos del usuario, incluidas consultas SQL, comprobaciones, análisis, inspección de tablas o cambios autorizados.
---

# Acceso a datos con RowLark

Usa siempre el MCP de RowLark como única vía de acceso a las bases de datos del usuario. Si el MCP falta, está caído o rechaza la autenticación, informa del bloqueo y pide que se abra RowLark o se configure el cliente con **Copy MCP configuration**. Mantén el acceso detenido hasta que el MCP esté disponible, aunque haya credenciales, herramientas SQL directas u otros conectores.

## Conexión y consulta

1. Llama a `list_connections`. Identifica la conexión por su ID o por un nombre y entorno que encajen inequívocamente con la petición. Si falta contexto o hay varias opciones válidas, muestra sus nombres y entornos y pregunta al usuario cuál usar. Espera la respuesta antes de abrir una conexión o ejecutar SQL. El campo `isOpen` indica si ya hay una sesión abierta.
2. Llama a `open_connection` con `connectionId` y guarda el `leaseId` devuelto. RowLark abre el perfil guardado o reutiliza la sesión que ya esté abierta.
3. Llama a `execute_query` con `connectionId`, `leaseId` y `sql`. Para BigQuery, pasa `location` si la consulta requiere una ubicación distinta de la configurada. Usa SQL de lectura para consultas de datos. Limita las escrituras y los cambios de esquema a lo que haya autorizado el usuario. En producción, espera la confirmación local que solicita RowLark.
4. Llama a `close_connection` con el mismo `connectionId` y `leaseId` al terminar, incluso si falla o se cancela la consulta. Libera solo los leases que hayas adquirido.

## Resultados y errores

Si el MCP devuelve un error, informa de la causa y, para permisos, incluye el mensaje y el `databaseCode` cuando estén disponibles. Respeta los permisos del perfil y las decisiones de aprobación. Si el resultado lleva `hasMore: true`, indica que las filas devueltas son parciales.
