import sys
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer


class RequestHandler(SimpleHTTPRequestHandler):
    def __init__(self, *args, directory: str, request_log: str, **kwargs):
        self.request_log = request_log
        super().__init__(*args, directory=directory, **kwargs)

    def do_GET(self):
        with open(self.request_log, "a", encoding="utf-8") as output:
            output.write(f"{self.path}\n")
        super().do_GET()


directory, request_log = sys.argv[1:]
handler = partial(RequestHandler, directory=directory, request_log=request_log)
ThreadingHTTPServer(("0.0.0.0", 18081), handler).serve_forever()
