# LOKI management API v1

Use the same LOKI server origin as the dashboard. The API uses device pairing
and `Authorization: Bearer TOKEN`. HTTPS is required for a deployed server.
Loopback HTTP is supported for development. Native API calls are separate from
browser sessions and their CSRF checks.

## Pairing

1. Send `POST /api/v1/auth/pair` with
   `{"scope":"repositories","name":"My CLI","platform":"desktop"}`.
2. Display `verification_uri` and `user_code`. Ask the user to sign in to LOKI
   and approve the code shown by their client.
3. At the returned `interval`, send `POST /api/v1/auth/pair/poll` with the same
   `scope` and the returned `device_code`. Continue polling on
   `authorization_pending` and back off on `slow_down`. A successful response
   contains the new `token`, user, and device.
4. Use `GET /api/v1/me` to check the account and grant. Use
   `DELETE /auth/v1/device` to revoke the current credential.

The `repositories` grant permits Skald management according to the user's current
repository permissions. It also works with permitted Save Sync and shared
files on the existing `/sync/v1` and `/files/v1` APIs. Request `owner` for
server administration. Only the installation owner can approve it, using
their current password and configured second factor. Grants expire after 90
days and can be revoked from **My account → Devices**. Regular sync and files
device tokens cannot call the management API.

`GET /api/v1/devices` lists the caller's own devices. Send `{"name":"New name"}`
to `POST /api/v1/devices/{id}` to rename one or use `DELETE` on that path
to revoke it.

A native application can also send `POST /api/v1/auth/login` with `scope` set to
`repositories`, plus `username`, `password`, `name`, and optional `platform`
and MFA `code`. Owner API access uses dashboard-approved pairing.

## Repositories

| Method and path | Operation |
| --- | --- |
| `GET /api/v1/repos` | List visible repos and whether the account can create one. |
| `POST /api/v1/repos` | Create a private repo. Send `name` and optionally `default_branch` or `upstream` to create a private fork. Returns `id` and `remote_url`. |
| `GET /api/v1/repos/{id}` | Read metadata, branches, files, and recent commits. |
| `DELETE /api/v1/repos/{id}` | Delete a repo as its owner or the installation owner. |
| `GET /api/v1/repos/{id}/file` | Read a path using the same `branch`, `revision`, `path`, and `raw` query parameters as the dashboard. |
| `GET, POST /api/v1/repos/{id}/permissions` | List or change user and group grants. Send `subject_kind`, `subject`, and `role` for writes. Use `remove` to remove a grant. The listing also reports secret access and the protected paths. |
| `POST /api/v1/repos/{id}/secret-access` | Grant or revoke Secret Access. Send `user` and `granted`. Only an account that can give the repository away may call it. |
| `POST /api/v1/repos/{id}/export` | Package the repository, with its secrets resealed under `passphrase`, as a ZIP download. |
| `POST /api/v1/repos/import` | Install an exported repository. Send multipart `name`, `passphrase`, and `archive`. |
| `POST /api/v1/repos/{id}/settings` | Set `default_branch` and `protect_default`. |
| `GET, POST /api/v1/repos/{id}/items` | List issues and PRs or create an item. |
| `GET, POST /api/v1/repos/{id}/items/{item}` | View or update an item. |
| `POST /api/v1/repos/{id}/credential` | Exchange API access for a temporary Skald bearer token. Send `{"write":true}` for a push or `{"write":false}` for a clone. Returns `token`, `expires`, and `remote_url`. |

Set `SKALD_TOKEN` for skald or send the token using the Bearer authorization
scheme on the returned remote URL. It is scoped to the requested repository and
expires within one hour. Revoking the paired device revokes its transfer
tokens. LOKI checks current membership and repository grants on each request.
See the [Skald protocol](https://github.com/LOKI-Server/skald-vcs/blob/main/docs/protocol-v1.md).

## Repository secrets

A repository can hold protected files that are not part of its history, such as
service credentials and signing keys. A `.skaldsecrets` file names them and the
contents are stored sealed, outside the commit graph. Only accounts with Secret
Access receive them.

Secret Access is independent of Read, Write and Manage. Whoever can give the
repository away always has it and may grant or revoke it for other people, who
also need at least read access. An account without it never receives secret
contents, cannot change a secret or the protected paths, and cannot push
ordinary files to a protected path. Repository tokens and device transfer tokens
follow the account's current Secret Access, so revoking it takes effect on the
next request. Writing a secret additionally needs write access.

Clients reach secrets through the Skald protocol routes under the repository
root, not this API. This API manages who may use them. See the
[secrets reference](https://github.com/LOKI-Server/skald-vcs/blob/main/docs/secrets.md).

Export seals the repository's own data key under a passphrase of at least 16
characters, so a repository moves to another installation without this
installation's key. Keep the passphrase with the archive and treat both as
credentials. Import reseals the key under the destination's own, verifies the
object graph, and counts the result against the importer's storage quota.

## Administration

`GET /api/v1/resources` lists resources visible to the caller. Owner grants can
also list `/api/v1/admin/users`, `/groups`, `/grants`, `/activity`, `/settings`, and `/backups`
under the same `/api/v1/admin` prefix.

Send `POST /api/v1/admin/actions` with `{"action":"…","id":"…","data":{…}}`.
The API supports the following actions with the same permission rules as the
dashboard:

| Action | Subject and fields |
| --- | --- |
| `user-create` | `data.username`. Returns an activation URL. |
| `user-status` | User ID and `data.status` of `approved`, `pending`, `rejected`, or `suspended`. |
| `reset-issue` | User ID. Returns a password reset URL. |
| `group-create` | `data.name`. |
| `group-delete` | Group ID. |
| `membership` | User ID, `data.group`, and `data.enabled`. |
| `resource-access` | Resource ID, `data.visibility` and `data.grants` with `subject_kind`, `subject`, and `role` per grant. |
| `share-save` | Existing share ID or empty for a new share. Send `data.name`, `data.root`, and optionally `data.excluded_extensions`. |
| `app-action` | App ID and `data.operation`, such as `enable` or `disable`. |
| `sync-quota` | User ID and `data.mb` in MiB or `null` for the default. |
| `backup` | Returns a local backup filename. |

Treat activation and reset URLs like credentials. Host configuration, server
relocation, backup download, and service configuration use the dashboard.
