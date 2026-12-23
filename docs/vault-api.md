# LOKI key vault API v1

Reads and changes the signed-in account's own passwords, access tokens and key
files. Use the same origin as the dashboard and a device token from the
[account API](auth-api.md) as `Authorization: Bearer TOKEN`. Any device token
works, whatever it was paired for, once the vault is unlocked for that device.
Use HTTPS outside loopback, and never log response bodies.

A server with a key vault lists `vault` in the `services` of `GET /auth/v1`.
Public `GET /vault/v1` returns the protocol version and the limits:
`{protocol:1, max_value_bytes, max_file_bytes, max_total_bytes}`.

## Unlocking a device

Until the account's password has been entered for a device, the entry endpoints
return 403 with code `vault_locked`. Ask for the password and send it:

`POST /vault/v1/unlock` with `{"current_password":"…","code":"…"}`. `code` is the
two-factor code and is only needed when the account uses one. Attempts count
towards the sign-in limits. Do not store the password.

The device then stays unlocked until `DELETE /vault/v1/unlock`, sign-out,
revocation or a password change.

## Entries

| Method and path | Operation |
| --- | --- |
| `GET /vault/v1/entries` | `{entries:[{id,name,created,updated,files:[{id,name,size}]}]}`, sorted by name. Values are not included. |
| `POST /vault/v1/entries` | Create an entry from `{"name":"…","value":"…"}`. Returns `id`. |
| `GET /vault/v1/entries/{id}` | One entry with its `value`. |
| `PUT /vault/v1/entries/{id}` | Change `name`, `value` or both. A field left out keeps its content. |
| `DELETE /vault/v1/entries/{id}` | Delete the entry and its files. |
| `POST /vault/v1/entries/{id}/files?name=release.jks` | Attach the raw request body as a file. A file with the same name is replaced. Returns `id`. |
| `GET /vault/v1/entries/{id}/files/{file}` | Download a file. |
| `DELETE /vault/v1/entries/{id}/files/{file}` | Remove a file. |

Names have 1 to 200 characters and are unique within an account, ignoring ASCII
case; a repeated name returns 409. An account can keep 2,000 entries and 100 MB in
total, with values up to 64 KB and files up to 5 MB. Going over returns 413.
Another account's entries return 404. Times are Unix seconds.

## How entries are stored

Values and file contents are sealed with AES-256-GCM under the installation key
in `vault.key`, and bound to their account and entry. Names, file names, sizes and
dates are stored as they are. This protects a copy of the database alone. The
server can open every vault, and backups include the key. Restoring a database
without its `vault.key` leaves the values unreadable.
