# HTTPS

NanoCloud itself speaks plain HTTP. That is fine at home, on your own
network. Before you make it reachable from the internet, put a **reverse
proxy** in front of it to handle HTTPS. Otherwise passwords and files
cross the internet unencrypted.

The proxy takes the HTTPS connections and passes the requests on to
NanoCloud. Caddy is the easiest choice, because it gets and renews the
certificate by itself. nginx works just as well.

You will need:

- a domain name pointing at your machine, e.g. `files.example.com`;
- ports 80 and 443 forwarded to it (80 is needed to get the certificate).

## Caddy

Install Caddy (https://caddyserver.com/docs/install), then use
[`packaging/Caddyfile.example`](https://github.com/nanocloud-app/nanocloud/blob/main/packaging/Caddyfile.example) as
`/etc/caddy/Caddyfile`:

```caddy
files.example.com {
	reverse_proxy 127.0.0.1:8080
}
```

```sh
sudo systemctl reload caddy
```

That is all. Caddy streams uploads and downloads, has no upload size
limit, and sends the headers NanoCloud needs (see below).

## nginx

```nginx
server {
    listen 443 ssl;
    http2 on;
    server_name files.example.com;

    ssl_certificate     /etc/letsencrypt/live/files.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/files.example.com/privkey.pem;

    # Uploads arrive in pieces of up to 64 MiB; downloads can be any size.
    client_max_body_size 0;

    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_http_version 1.1;

        # Who the browser asked for, and who the browser is.
        proxy_set_header Host              $host;
        proxy_set_header X-Forwarded-For   $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;

        # Stream request and response bodies instead of buffering them on
        # the proxy's disk: uploads show real progress, and downloads and
        # video seeking start at once.
        proxy_request_buffering off;
        proxy_buffering off;

        # Allow slow transfers on slow links.
        proxy_read_timeout 300s;
        proxy_send_timeout 300s;
    }
}

server {
    listen 80;
    server_name files.example.com;
    return 301 https://$host$request_uri;
}
```

[Certbot](https://certbot.eff.org/) can get the certificate
(`sudo certbot --nginx -d files.example.com`).

What goes wrong without these lines:

| Missing | Effect |
|---|---|
| `client_max_body_size` | Uploads of files over 1 MB fail with "413 Request Entity Too Large". |
| `proxy_set_header Host $host` | Every change (login, upload, delete) is refused with "403: Cross-site requests are not allowed", because the browser's address no longer matches. |
| `X-Forwarded-For` | The audit log and the login throttle see every visitor as `127.0.0.1`; one person's wrong passwords slow down everybody's logins. |
| `X-Forwarded-Proto` | With `cookie_secure = "auto"`, the login cookie is not marked secure. |
| `proxy_buffering off` / `proxy_request_buffering off` | Transfers still work, but the proxy first stores them on its own disk. |

## What NanoCloud needs from a proxy

NanoCloud believes the `X-Forwarded-For`, `X-Forwarded-Proto` and
`X-Forwarded-Host` headers only from addresses listed in
`trusted_proxies` in `config.toml`. Anyone can send these headers, so
NanoCloud ignores them from everyone else.

The default is the same machine only:

```toml
trusted_proxies = ["127.0.0.1", "::1"]
```

If the proxy runs elsewhere, add its address or network. Examples: another
machine, or a container with Docker's default networks:

```toml
trusted_proxies = ["127.0.0.1", "::1", "172.16.0.0/12"]
```

You can then also keep NanoCloud from being reached around the proxy by
listening on the loopback address only (if the proxy is on the same
machine):

```toml
bind = "127.0.0.1"
```

### The login cookie

`cookie_secure` decides when the login cookie gets the `Secure` flag.
With that flag, browsers send the cookie over HTTPS only.

| Value | Behaviour |
|---|---|
| `"auto"` (default) | Secure when the browser connected over HTTPS: directly, or through a trusted proxy that says so in `X-Forwarded-Proto`. Logins work both on `https://files.example.com` and on `http://192.168.1.20:8080` at home. |
| `"always"` | Always secure. Logging in over plain HTTP stops working. Choose this if NanoCloud is reachable only through the proxy. |
| `"never"` | Never. Not recommended. |

### Checking it

1. Open `https://files.example.com` and log in.
2. Upload a file, then look at the audit log (☰ → Admin → Audit log). The
   entry must show your real IP address, not `127.0.0.1`. If it shows
   the proxy's address, add the proxy to `trusted_proxies`.

## Running NanoCloud in a subfolder

NanoCloud can share a domain with other sites, under a path such as
`https://example.com/files/`. Every link in its pages is relative, so the
proxy only has to strip the prefix before passing the request on.

Caddy:

```caddy
example.com {
	redir /files /files/
	handle_path /files/* {
		reverse_proxy 127.0.0.1:8080
	}
}
```

nginx (the trailing `/` in `proxy_pass` strips the prefix; keep the other
lines from the example above):

```nginx
location = /files { return 301 /files/; }
location /files/ {
    proxy_pass http://127.0.0.1:8080/;
    # ... the proxy_set_header and buffering lines as above
}
```

The login cookie then applies to the whole domain, as it would on a domain
of its own.
