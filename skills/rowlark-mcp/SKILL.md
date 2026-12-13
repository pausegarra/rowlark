---
name: rowlark-mcp
description: Use whenever a task requires access to the user's databases, including SQL queries, checks, analysis, table inspection, or authorized changes.
---

# Database access with RowLark

Use the RowLark MCP server as the sole way to access the user's databases. If the server is missing, unavailable, or rejects authentication, report the blocker and ask the user to open RowLark or configure the client using **Copy MCP configuration**. Wait until the MCP server is available before accessing the database, even if credentials, direct SQL tools, or other connectors are available.

## Connect and run queries

1. Call `list_connections`. Identify the connection by its ID or by a name and environment that clearly match the request. If context is missing or several connections match, show their names and environments and ask the user which one to use. Wait for the answer before opening a connection or running SQL. The `isOpen` field indicates whether a session is already open.
2. Call `open_connection` with `connectionId` and keep the returned `leaseId`. RowLark opens the saved profile or reuses the existing session.
3. Call `execute_query` with `connectionId`, `leaseId`, and `sql`. For BigQuery, pass `location` if the query requires a location other than the configured one. Use read-only SQL when retrieving data. Limit writes and schema changes to what the user has authorized. For production queries, wait for the local confirmation requested by RowLark.
4. Call `close_connection` with the same `connectionId` and `leaseId` when finished, even if the query fails or is canceled. Release only leases you acquired.

## Results and errors

If the MCP server returns an error, report the cause. For permission errors, include the message and `databaseCode` when available. Respect profile permissions and approval decisions. If the result includes `hasMore: true`, say that the response contains only some of the rows.
