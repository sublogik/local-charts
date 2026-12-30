# Private sync server

A small server that keeps your devices in sync when a shared folder does not suit you. **You run it. The Local Charts developers do not host one and cannot reach yours.** For two Windows computers, a OneDrive or Google Drive folder is simpler. See the [device sync guide](../../docs/device-sync.md).

| Choose | If you have | In Local Charts, pick |
| --- | --- | --- |
| [Cloudflare Worker](#option-1-cloudflare-worker) | A Cloudflare account. No computer has to stay on | **Cloudflare Workers** on Windows, **Private server** on Android |
| [Your own server](#option-2-your-own-server) | An always-on machine and a domain name with HTTPS | **Own server** on Windows, **Private server** on Android |

Both do the same job. Each installation holds **one workspace** and takes one token.

## What the server can see

Devices encrypt your changes before sending them. The pairing code that unlocks them is never sent to the server.

| The server can see | The server cannot read |
| --- | --- |
| Your token and IP addresses | Symbols, watchlists and their names |
| When devices connect, and how many changes there are and how big | Layouts, drawings, images and templates |
| A workspace ID, which is derived from the key but does not reveal it | The pairing code |

The code here writes no request logs and stores no IP addresses. Cloudflare, your host and your HTTPS proxy may keep their own records.

Someone who gets **only the token** cannot read your data, but change the token if that happens. Someone with **the token and the pairing code** can read everything. Keep them apart.

## Before you start

Install [Node.js](https://nodejs.org) 22.19 or newer. You need this folder from the [source code](https://github.com/sublogik/local-charts). Then make a token:

```sh
node -e "console.log(require('node:crypto').randomBytes(32).toString('base64url'))"
```

Save it in a password manager. A token has 24 to 256 characters, using only letters, digits and `. _ ~ -`. Use a random one, not a password you know.

## Option 1: Cloudflare Worker

It uses one SQLite Durable Object, which Cloudflare also offers on its free plan. [Limits and charges](https://developers.cloudflare.com/durable-objects/platform/pricing/) are Cloudflare's.

In this folder, run

```sh
npm ci
npx wrangler login
npx wrangler deploy
npx wrangler secret put SYNC_TOKEN
```

1. Sign in to Cloudflare when the browser opens.
2. Note the address that `deploy` prints. It ends in `workers.dev`.
3. Paste your token when `secret put` asks. The Worker refuses every request until it has a valid token.

Now [check it](#check-it).

## Option 2: Your own server

The server needs only `server.mjs` and the `src` folder. There is nothing to install with npm. Try it first:

```sh
SYNC_TOKEN='your-token' SYNC_DB='/path/to/workspace.sqlite' node server.mjs
```

In PowerShell:

```powershell
$env:SYNC_TOKEN = 'your-token'
$env:SYNC_DB = 'C:\path\to\workspace.sqlite'
node server.mjs
```

| Setting | Meaning |
| --- | --- |
| `SYNC_TOKEN` | Required. The token you made |
| `SYNC_DB` | The database file. The default is `local-charts.sqlite` in the current folder. The folder must exist |
| `PORT` | The local port. The default is `8914` |

Node may warn that SQLite is experimental. That is expected.

### Add HTTPS

The server listens on `127.0.0.1` only, and the apps accept only `https://` addresses. Run a proxy **on the same machine** to provide HTTPS. Do not open port 8914 to the internet.

With [Caddy](https://caddyserver.com), which gets the certificate for you, the whole configuration is:

```
charts.example.org {
    reverse_proxy 127.0.0.1:8914
}
```

With nginx, add this to a `server` block that already has a certificate:

```nginx
location / {
    proxy_pass http://127.0.0.1:8914;
    client_max_body_size 2m;
    access_log off;
}
```

Keep the `2m` line. One upload can be 1.5 MB, and nginx refuses anything over 1 MB unless told otherwise. The app then reports that storage is full.

Give the server a domain or subdomain of its own. The apps do not accept an address with a path, such as `https://example.org/charts`.

### Keep it running

On Linux with systemd, put the files in `/opt/local-charts`. Save `SYNC_TOKEN=your-token` in `/etc/local-charts.env` and make that file readable only by root. Then create `/etc/systemd/system/local-charts.service`:

```ini
[Unit]
Description=Local Charts private sync server
After=network.target

[Service]
ExecStart=/usr/bin/node /opt/local-charts/server.mjs
EnvironmentFile=/etc/local-charts.env
Environment=SYNC_DB=/var/lib/local-charts/workspace.sqlite
DynamicUser=yes
StateDirectory=local-charts
Restart=on-failure

[Install]
WantedBy=multi-user.target
```

Run `systemctl enable --now local-charts`. Change `/usr/bin/node` if `which node` shows another path.

## Check it

Replace the address with yours. The first command should answer `401`, the second `200`. In PowerShell, type `curl.exe` instead of `curl`.

```sh
curl -i https://charts.example.org/v1/00000000000000000000000000000000
curl -i -H "Authorization: Bearer your-token" https://charts.example.org/v1/00000000000000000000000000000000
```

Once a device has set up its workspace, the second command answers `409`. That is correct: the server is already taken by your workspace.

In Local Charts, open **Settings → Device sync**. Enter just the address, such as `https://charts.example.org`, and the token. Choose **Set up here** on the first device only, and **Join existing** on the others. [Pairing steps](../../docs/device-sync.md#pair-two-devices).

## Look after it

**Change the token.** On a Worker, run `npx wrangler secret put SYNC_TOKEN` again. On your own server, change `SYNC_TOKEN` and restart. Then, on each device, copy the pairing code, choose **Remove pairing** and join again with the new token. Local data stays.

**Back up your own server.** Stop it, then copy the database together with any files beside it ending in `-wal` and `-shm`. Every device also has its own working copy. If you restore an old backup, devices that saw later changes will report missing files.

**Start a fresh workspace.** Do this if someone got the pairing code, or the workspace is full at 128 MiB, 10,000 uploads or 100,000 changes. Remove the pairing on every device first. Then

- on your own server, point `SYNC_DB` to a new file and restart
- on Cloudflare, deploy a second Worker: `npx wrangler deploy --name charts-2`, then `npx wrangler secret put SYNC_TOKEN --name charts-2`

Use a new token, and choose **Set up here** on the device with the best copy.

**Delete everything.** The server only adds data. The apps cannot delete it.

- On your own server, stop it and delete the database with its `-wal` and `-shm` files, and any backups.
- On Cloudflare, run `npx wrangler delete`. Then open Durable Objects in the Cloudflare dashboard and check that nothing named `local-charts-private-workspace` is left.

## If something is wrong

The apps give one upload up to three minutes. If you use another proxy, let it wait that long.

| The app says | Look at |
| --- | --- |
| Check folder access or permissions, or the server token | The token is wrong |
| Storage or the workspace is full | A limit above was reached, or the proxy refuses uploads over 1 MB |
| This storage holds a different workspace | The server is already in use with another pairing code. Join that workspace, or [start a fresh one](#look-after-it) |
| No workspace found, or no complete workspace here yet | The server is empty: no device has set up a workspace on it yet, the address leads to a different server, or `SYNC_DB` points to a new or missing file. Another pairing code gives the message above instead |
| Files are missing | An old backup was restored, or the database was replaced |
| The server is unavailable, or storage could not be reached | The server, proxy or certificate. Run the two commands above |

After 20 wrong tokens in a minute, the server answers `429` to further wrong ones. The right token still works.

## Tests

```sh
npm ci
npm run check
npm test
```

The tests run both versions on your own computer with temporary storage. They need no Cloudflare account and touch no deployed Worker.
