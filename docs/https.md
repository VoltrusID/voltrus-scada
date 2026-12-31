# HTTPS

Voltrus serves HTTPS itself: no reverse proxy, no extra program. Add one line to
`config.yaml` and restart:

```yaml
tls: {}
```

Open `https://<server>:3000` (the port stays `server_port`). On the first start
the server makes its own certificate in `tls/` beside the database, for
`localhost`, this computer's name and anything in `hosts:`. Browsers do not know
who made it, so each one asks once whether to trust it. To avoid that, install
`tls/server.crt` as trusted on the operator computers, or use a certificate from
your plant's CA.

## Your own certificate

```yaml
tls:
  cert_file: /etc/voltrus/scada.crt   # the chain, PEM, the server's own first
  key_file: /etc/voltrus/scada.key    # PEM: PKCS#8, PKCS#1 or SEC1
```

Both files are looked at once a minute: a renewed certificate (Let's Encrypt, a
plant CA) is used for new connections without a restart. A pair that does not
load, or does not belong together, stops the server at a start; while it runs,
the certificate in use stays and the log says why.

| Setting | Meaning |
| --- | --- |
| `tls:` | present, even empty, turns HTTPS on |
| `tls.cert_file`, `tls.key_file` | set both, or neither for a self-signed certificate |
| `tls.hosts` | more names and addresses for the self-signed certificate, e.g. `[scada.plant.local, 10.0.0.5]`. It is made once: delete the `tls/` folder to make it again after changing this |

The self-signed certificate lasts 397 days and is made again at the first start
after 300. A server that runs longer than that without a restart needs one.

## What happens to plain HTTP

It stays on the same port, for this computer only:

- From **this computer** (`127.0.0.1`, `::1`) plain HTTP works as before: health
  checks, the local station console, the `voltrus` command line, and a reverse
  proxy or tunnel on the same machine.
- From **the network**, a page opened with `http://` is sent on to `https://`.
  Anything that carries data (a sign-in, a write, an API call that is not a GET)
  is refused with `426 Upgrade Required`: change its address to `https://`.

A reverse proxy on **another machine** has to use `https://` to reach Voltrus, or
leave `tls:` out and let the proxy do it.

Login cookies get the `Secure` attribute for everyone on the network
(`cookie_secure: auto`, the default).

## Clients

- **Native console:** use `https://` as the server address. For a self-signed or
  plant certificate, install it on the computer or name it in the console's
  `config.toml` (`ca_file = "/path/to/server.crt"`).
- **Scripts:** `curl --cacert tls/server.crt https://…`.

## Not covered

- TLS 1.2 and 1.3 only, HTTP/1.1.
- No client certificates and no automatic Let's Encrypt; a tool such as certbot
  can write the files.
- `Strict-Transport-Security` is not sent, as it would lock browsers out of a
  server whose certificate they do not trust yet.
- The built-in MQTT broker has no TLS.
