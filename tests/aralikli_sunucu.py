"""Test için Range (kısmi indirme) destekleyen basit dosya sunucusu.
Kullanım: python3 -I aralikli_sunucu.py <port> <klasör>"""
import http.server, os, re, sys

KLASOR = os.path.abspath(sys.argv[2])


class Isleyici(http.server.SimpleHTTPRequestHandler):
    def __init__(self, *a, **k):
        super().__init__(*a, directory=KLASOR, **k)

    def log_message(self, *a):
        pass

    def do_GET(self):
        yol = self.translate_path(self.path)
        aralik = self.headers.get("Range")
        if not aralik or not os.path.isfile(yol):
            return super().do_GET()
        m = re.match(r"bytes=(\d*)-(\d*)$", aralik.strip())
        boyut = os.path.getsize(yol)
        if not m:
            self.send_error(416)
            return
        bas = int(m.group(1)) if m.group(1) else max(0, boyut - int(m.group(2) or 0))
        son = int(m.group(2)) if m.group(1) and m.group(2) else boyut - 1
        son = min(son, boyut - 1)
        if bas > son:
            self.send_response(416)
            self.send_header("Content-Range", f"bytes */{boyut}")
            self.end_headers()
            return
        self.send_response(206)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Range", f"bytes {bas}-{son}/{boyut}")
        self.send_header("Content-Length", str(son - bas + 1))
        self.send_header("Accept-Ranges", "bytes")
        self.end_headers()
        with open(yol, "rb") as f:
            f.seek(bas)
            kalan = son - bas + 1
            while kalan > 0:
                parca = f.read(min(65536, kalan))
                if not parca:
                    break
                try:
                    self.wfile.write(parca)
                except (BrokenPipeError, ConnectionResetError):
                    return
                kalan -= len(parca)


http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Isleyici).serve_forever()
