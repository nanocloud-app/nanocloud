# HTTPS

NanoCloud itself speaks plain HTTP and has no built-in HTTPS. That is fine
at home, on your own network. Before you make it reachable from the
internet, put a **reverse proxy** or a **tunnel** in front of it to handle
HTTPS. Otherwise passwords and files cross the internet unencrypted.

The proxy takes the HTTPS connections and passes the requests on to
NanoCloud. It also gets and renews the certificate, so there is nothing to
renew by hand. Proxies do this well and are shared by all your
self-hosted programs, so NanoCloud leaves the job to them.

## Which setup?

| Your situation | Setup |
|---|---|
| You have a domain and can forward ports 80 and 443 to this machine | [Caddy](#caddy) (easiest), [nginx](#nginx) or [Nginx Proxy Manager](#nginx-proxy-manager) (web interface) |
| Home network only, no domain | [Caddy with its own certificate authority](#at-home-without-a-domain) |
| You have a domain, but NanoCloud should stay on the home network | [Your domain, on the home network only](#your-domain-on-the-home-network-only) |
| You cannot or do not want to open ports (or your provider gives you no public IPv4 address) | [Tailscale](#tailscale) or [Cloudflare Tunnel](#cloudflare-tunnel) |

Whichever you choose, read [What NanoCloud needs from a
proxy](#what-nanocloud-needs-from-a-proxy). Running Pi-hole on the same
machine? See [Pi-hole on the same machine](#pi-hole-on-the-same-machine).

## Caddy

You will need:

- a domain name pointing at your machine, e.g. `files.example.com`;
- ports 80 and 443 forwarded to it (80 is needed to get the certificate).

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

## Nginx Proxy Manager

[Nginx Proxy Manager](https://nginxproxymanager.com/) is nginx with a web
interface, and gets Let's Encrypt certificates with a few clicks. Add a
proxy host for your domain, pointing at NanoCloud's address and port, and
request a certificate on its SSL tab. On the Advanced tab, add:

```nginx
client_max_body_size 0;
proxy_request_buffering off;
proxy_buffering off;
proxy_read_timeout 300s;
proxy_send_timeout 300s;
```

Nginx Proxy Manager runs in Docker, so NanoCloud sees its requests coming
from a Docker network address. Add that network to `trusted_proxies` (see
[below](#what-nanocloud-needs-from-a-proxy)).

## At home without a domain

Without a domain, no public certificate authority (such as Let's Encrypt)
will give you a certificate: they never issue them for addresses like
`192.168.1.20` or names that exist only on your network. Caddy can instead
run a small **certificate authority of its own** and renew the
certificates it issues by itself. Each device then has to trust that
certificate authority once; after that, the browser shows no warning.

1. Optional, but recommended: give the machine a fixed address in your
   router (a DHCP reservation), and a name in your local DNS (for example a
   "Local DNS record" in Pi-hole). Use a name ending in `.home.arpa`, which
   is reserved for home networks. Avoid `.local`, which belongs to
   Bonjour/Avahi and clashes with them, and endings like `.dev` or `.app`,
   which are real top-level domains that browsers only open over HTTPS.

2. In `/etc/caddy/Caddyfile`, list the names and addresses you use:

   ```caddy
   nanocloud.home.arpa, 192.168.1.20 {
   	tls internal
   	reverse_proxy 127.0.0.1:8080
   }
   ```

   Then `sudo systemctl reload caddy`.

3. Copy Caddy's root certificate to each device and install it as a trusted
   certificate authority. For the Caddy package on Linux, it is
   `/var/lib/caddy/.local/share/caddy/pki/authorities/local/root.crt`; in
   the official Docker image, `/data/caddy/pki/authorities/local/root.crt`.
   Installing it:

   | Device | How |
   |---|---|
   | iPhone, iPad | Open the file (AirDrop, mail or Safari), install the downloaded profile in Settings, then turn it on under Settings → General → About → Certificate Trust Settings. |
   | Android | Settings → Security → Encryption & credentials → Install a certificate → CA certificate (the exact menu differs between phones). |
   | Windows | Open the file → Install Certificate → place it in "Trusted Root Certification Authorities". |
   | macOS | Open the file in Keychain Access, then set it to "Always Trust". |
   | Firefox | Firefox may keep its own list: Settings → Privacy & Security → Certificates → View Certificates → Authorities → Import. |

The root certificate stays the same when Caddy renews the others, so each
device does this only once. Devices that cannot install it (many smart TVs
and media players) can keep using `http://192.168.1.20:8080`, as long as
NanoCloud still listens on the network.

> **Keep the root's key private.** A device that trusts Caddy's
> certificate authority would believe any certificate it signs, for any
> website. Caddy keeps the key in its data directory, readable only by
> Caddy. Do not copy that directory around; copy only `root.crt`.

## Your domain, on the home network only

If you own a domain, you can get a real certificate for a name that points
at your home network only, so no device has to install anything:

1. In your local DNS (e.g. a Pi-hole "Local DNS record"), point
   `files.example.com` at the machine's home address, e.g. `192.168.1.20`.
   Keep it out of your public DNS: many routers drop public names that
   point at home addresses (protection against "DNS rebinding").
2. Let's Encrypt cannot reach a machine on your home network, so prove that
   the domain is yours through your DNS provider instead (the "DNS
   challenge"). Caddy needs a plugin for your DNS provider for this: download
   Caddy with it from https://caddyserver.com/download, or build it with
   `xcaddy`. For Cloudflare, with an API token allowed to edit DNS:

   ```caddy
   files.example.com {
   	tls {
   		dns cloudflare {env.CF_API_TOKEN}
   	}
   	reverse_proxy 127.0.0.1:8080
   }
   ```

   certbot (with its DNS plugin for your provider) and nginx work as well.

No ports need to be opened. The name works only on devices that use your
local DNS, so not on phones on mobile data. Every certificate is listed in
public logs (Certificate Transparency), so the name `files.example.com`
becomes public, but not your address.

## Tailscale

[Tailscale](https://tailscale.com/) connects your devices into a private
network that works from anywhere, without opening ports. It also gives the
machine a name like `pi.your-tailnet.ts.net` with a real certificate:

1. Install Tailscale on the NanoCloud machine and on every device that
   should reach it.
2. In the Tailscale admin console, enable MagicDNS and HTTPS certificates.
3. On the NanoCloud machine:

   ```sh
   sudo tailscale serve --bg 8080
   ```

NanoCloud is then at `https://pi.your-tailnet.ts.net` for your devices
only. `tailscale funnel` would open it to the whole internet instead.
Tailscale passes requests on from the same machine, which NanoCloud
trusts by default.

## Cloudflare Tunnel

[Cloudflare Tunnel](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/)
makes NanoCloud reachable on your domain (which must use Cloudflare's DNS)
without opening ports: the `cloudflared` program on your machine connects
out to Cloudflare, and Cloudflare handles HTTPS. Create a tunnel with a
public hostname such as `files.example.com` and the service
`http://localhost:8080`.

NanoCloud uploads files in pieces of at most 64 MiB, which fits within
Cloudflare's request size limit. All your files then pass through
Cloudflare, and its terms of service limit how much video may be streamed
through it; check them if you stream video.

## Pi-hole on the same machine

Pi-hole v6 serves its own web interface on ports 80 and 443, which a proxy
on the same machine needs too. Move Pi-hole's web interface to other
ports, e.g.:

```sh
sudo pihole-FTL --config webserver.port '8081o,8443os'
```

Pi-hole's web interface is then at `http://pi.hole:8081/admin`.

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
