#!/usr/bin/env python3
"""Sahte Telegram Bot API sunucusu (yalnız test için).

telegram-bot-api gibi --http-port ile çalışır. Botun çağırdığı yöntemleri kaydeder,
testin eklediği güncellemeleri getUpdates ile verir. Yüklenen dosyalar (file://)
gerçekten var mı diye bakar ve boyutunu kaydeder.

Test uçları:
  POST /_ekle    gövde: güncelleme (JSON)       -> getUpdates kuyruğuna eklenir
  GET  /_kayit                                    -> yapılan bütün çağrılar
"""
import hashlib
import json
import os
import sys
import threading
import time
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

port = 8081
for a in sys.argv[1:]:
    if a.startswith("--http-port="):
        port = int(a.split("=", 1)[1])
    if a == "--version":
        print("Bot API 0.0 (sahte)")
        sys.exit(0)

kilit = threading.Condition()
kuyruk = []
kayit = []
sira = [1]
mesaj_no = [100]


def yerel_yol(uri):
    if not isinstance(uri, str) or not uri.startswith("file://"):
        return None
    return urllib.parse.unquote(uri[len("file://"):])


class Isleyici(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def yanit(self, kod, govde):
        b = json.dumps(govde).encode()
        self.send_response(kod)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)

    def govde(self):
        n = int(self.headers.get("Content-Length") or 0)
        v = self.rfile.read(n) if n else b"{}"
        try:
            return json.loads(v or b"{}")
        except Exception:
            return {}

    def do_GET(self):
        if self.path == "/_kayit":
            with kilit:
                return self.yanit(200, kayit)
        return self.yanit(404, {"ok": False, "error_code": 404, "description": "Not Found"})

    def do_POST(self):
        g = self.govde()
        if self.path == "/_ekle":
            with kilit:
                g["update_id"] = sira[0]
                sira[0] += 1
                kuyruk.append(g)
                kilit.notify_all()
            return self.yanit(200, {"ok": True})
        parca = self.path.strip("/").split("/")
        if len(parca) != 2 or not parca[0].startswith("bot"):
            return self.yanit(404, {"ok": False, "error_code": 404, "description": "Not Found"})
        yontem = parca[1]
        kayit_g = {"yontem": yontem, "govde": g}
        sonuc = True
        if yontem == "getMe":
            sonuc = {"id": 42, "is_bot": True, "first_name": "Deneme", "username": "deneme_bot", "can_read_all_group_messages": True}
        elif yontem == "getUpdates":
            bitis = time.time() + min(float(g.get("timeout", 0)), 5)
            with kilit:
                while True:
                    hazir = [u for u in kuyruk if u["update_id"] >= g.get("offset", 0)]
                    if hazir or time.time() >= bitis:
                        break
                    kilit.wait(0.2)
                kuyruk[:] = [u for u in kuyruk if u["update_id"] >= g.get("offset", 0)]
            return self.yanit(200, {"ok": True, "result": hazir})
        elif yontem == "sendMediaGroup":
            kayit_g["medya_var"] = [os.path.isfile(yerel_yol(m.get("media")) or "") for m in g.get("media", [])]
            with kilit:
                sonuc = []
                for _ in g.get("media", []):
                    mesaj_no[0] += 1
                    sonuc.append({"message_id": mesaj_no[0], "chat": {"id": g.get("chat_id")}})
        elif yontem in ("sendMessage", "sendVideo", "sendDocument", "sendAudio", "sendPhoto"):
            for alan in ("video", "document", "audio", "thumbnail", "photo"):
                y = yerel_yol(g.get(alan))
                if y is not None:
                    kayit_g[alan + "_var"] = os.path.isfile(y)
                    kayit_g[alan + "_boyut"] = os.path.getsize(y) if os.path.isfile(y) else -1
                    if os.path.isfile(y) and os.path.getsize(y) < 64 * 1024 * 1024:
                        with open(y, "rb") as f:
                            kayit_g[alan + "_icerik"] = f.read().hex() if alan == "document" and y.split(".")[-1].isdigit() else None
                            kayit_g[alan + "_md5"] = hashlib.md5(bytes.fromhex(kayit_g[alan + "_icerik"])).hexdigest() if kayit_g[alan + "_icerik"] else None
            if yontem != "sendMessage" and g.get("video") and not kayit_g.get("video_var"):
                with kilit:
                    kayit.append(kayit_g)
                return self.yanit(400, {"ok": False, "error_code": 400, "description": "Bad Request: file not found"})
            if yontem != "sendMessage":
                time.sleep(0.5)
            with kilit:
                mesaj_no[0] += 1
                sonuc = {"message_id": mesaj_no[0], "chat": {"id": g.get("chat_id")}}
        elif yontem == "getFile":
            # Testte file_id yerel dosya yoludur (yerel Bot API sunucusu gibi).
            sonuc = {"file_id": g.get("file_id"), "file_path": g.get("file_id")}
        elif yontem == "logOut":
            sonuc = True
        with kilit:
            kayit.append(kayit_g)
        return self.yanit(200, {"ok": True, "result": sonuc})


ThreadingHTTPServer(("127.0.0.1", port), Isleyici).serve_forever()
