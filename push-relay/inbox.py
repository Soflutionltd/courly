"""One private TLS IMAP status check. Never fetch messages or log server replies."""
import imaplib
import ipaddress
import json
import re
import socket
import ssl
import sys


def public_socket(host, port, timeout):
    for family, kind, proto, _, addr in socket.getaddrinfo(
            host, port, socket.AF_INET, socket.SOCK_STREAM):
        address = ipaddress.ip_address(addr[0])
        if not address.is_global or address.is_multicast or address.is_reserved:
            continue
        stream = socket.socket(family, kind, proto)
        stream.settimeout(timeout)
        try:
            stream.connect(addr)
            if stream.getsockname()[0] == addr[0]:
                raise ValueError("Local destination")
            return stream
        except OSError:
            stream.close()
    raise ValueError("No public endpoint")


class Inbox(imaplib.IMAP4):
    def _create_socket(self, timeout):
        stream = public_socket(self.host, self.port, timeout)
        if self.direct:
            return self.context.wrap_socket(stream, server_hostname=self.host)
        return stream


def status(account):
    host, port = account["host"], account["port"]
    if port not in (143, 993) or account["security"] not in ("tls", "starttls"):
        raise ValueError("Unsupported transport")
    if not re.fullmatch(r"[a-zA-Z0-9.-]{1,253}", host) or "." not in host:
        raise ValueError("Invalid host")
    user, password = account["user"], account["password"]
    for field in (user, password):
        if not field or re.search(r"[\x00-\x1f\x7f]", field):
            raise ValueError("Invalid credentials")
    client = Inbox.__new__(Inbox)
    client.direct = account["security"] == "tls"
    client.context = ssl.create_default_context()
    client.__init__(host, port, timeout=9)
    with client:
        if not client.direct:
            client.starttls(client.context)
        if "AUTH=PLAIN" in client.capabilities:
            client.authenticate("PLAIN", lambda _: ("\0" + user + "\0" + password).encode())
        else:
            client.login(client._quote(user), password)
        code, rows = client.status("INBOX", "(UIDVALIDITY UIDNEXT)")
        if code != "OK":
            raise ValueError("Status unavailable")
        fields = dict(re.findall(rb"(UIDVALIDITY|UIDNEXT) (\d+)", rows[0].upper()))
        return [int(fields[name]) for name in (b"UIDVALIDITY", b"UIDNEXT")]


if __name__ == "__main__":
    try:
        print(json.dumps(status(json.load(sys.stdin))))
    except Exception:
        sys.exit(1)
