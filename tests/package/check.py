"""Run the packaged bot in the image of its Lambda runtime, with the memory of the deployed
function, and report the memory and time that it needs.

Needs Docker, openssl and the package (see CONTRIBUTING.md). Everything it talks to is a fake server in
this process, except for Docker downloading the image. It fails if the bot does not answer.
"""

import http.client
import json
import re
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PACKAGE = ROOT / "target/lambda/bootstrap/bootstrap.zip"
TEMPLATE = (ROOT / "template.yaml").read_text()
PHOTO = ROOT / "tests/package/photo.jpg"
IMAGE = "public.ecr.aws/lambda/provided:al2023"

MEMORY_MB = int(re.search(r"MemorySize: (\d+)", TEMPLATE)[1])
TIMEOUT = int(re.search(r"Timeout: (\d+)", TEMPLATE)[1])
# Lambda gives one vCPU for each 1,769 MB.
CPUS = MEMORY_MB / 1769

TOKEN = "1:fake-token"
SECRET = "fake-secret"
PARAMETERS = {"/test/token": TOKEN, "/test/webhook-secret": SECRET}


class FakeServices(BaseHTTPRequestHandler):
    """Telegram and the SSM parameter store."""

    sent = []
    photo = b""

    def log_message(self, *args):
        pass

    def answer(self, body, content_type="application/json"):
        if not isinstance(body, bytes):
            body = json.dumps(body).encode()
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path.startswith(f"/file/bot{TOKEN}/"):
            return self.answer(self.photo, "image/jpeg")
        self.do_POST()

    def read_body(self):
        if self.headers.get("Transfer-Encoding") != "chunked":
            return self.rfile.read(int(self.headers.get("Content-Length", 0)))
        body = b""
        while size := int(self.rfile.readline(), 16):
            body += self.rfile.read(size)
            self.rfile.readline()
        self.rfile.readline()
        return body

    def do_POST(self):
        body = self.read_body()
        if self.headers.get("X-Amz-Target") == "AmazonSSM.GetParameters":
            names = json.loads(body)["Names"]
            return self.answer(
                {"Parameters": [{"Name": name, "Value": PARAMETERS[name]} for name in names]},
                "application/x-amz-json-1.1",
            )
        method = self.path.split("?")[0].removeprefix(f"/bot{TOKEN}/")
        if method == "getUserProfilePhotos":
            size = {"file_id": "photo", "file_unique_id": "photo", "width": 640, "height": 640}
            return self.answer({"ok": True, "result": {"total_count": 1, "photos": [[size]]}})
        if method == "getFile":
            return self.answer({"ok": True, "result": {"file_id": "photo", "file_path": "a.jpg"}})
        self.sent.append((method, len(body)))
        self.answer({"ok": True, "result": {}})


def docker(*args):
    return subprocess.run(
        ["docker", *args], check=True, stdout=subprocess.PIPE, text=True
    ).stdout.strip()


def event(message):
    """A request to a Lambda function URL."""
    return {
        "version": "2.0",
        "routeKey": "$default",
        "rawPath": "/",
        "rawQueryString": "",
        "headers": {
            "content-type": "application/json",
            "x-telegram-bot-api-secret-token": SECRET,
        },
        "requestContext": {
            "accountId": "anonymous",
            "apiId": "test",
            "domainName": "test.lambda-url.us-east-1.on.aws",
            "domainPrefix": "test",
            "http": {
                "method": "POST",
                "path": "/",
                "protocol": "HTTP/1.1",
                "sourceIp": "127.0.0.1",
                "userAgent": "test",
            },
            "requestId": "test",
            "routeKey": "$default",
            "stage": "$default",
            "time": "01/Jan/2026:00:00:00 +0000",
            "timeEpoch": 1767225600000,
        },
        "body": json.dumps({"update_id": 1, "message": message}),
        "isBase64Encoded": False,
    }


def command(text, **fields):
    length = len(text.split(" ")[0])
    return {
        "message_id": 2,
        "date": 1767225600,
        "chat": {"id": 1, "type": "private"},
        "from": {"id": 1, "is_bot": False, "first_name": "Ana"},
        "text": text,
        "entities": [{"type": "bot_command", "offset": 0, "length": length}],
        **fields,
    }


def quote(text, context="no churrasco"):
    replied = {
        "message_id": 1,
        "date": 1767225600,
        "chat": {"id": 1, "type": "private"},
        "from": {"id": 2, "is_bot": False, "first_name": "Bruno", "last_name": "Souza"},
        "text": text,
    }
    return command(f"/quote {context}", reply_to_message=replied)


def invoke(port, message):
    """Send a message to the bot and return how long it takes, in seconds."""
    FakeServices.sent.clear()
    start = time.monotonic()
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=TIMEOUT)
    connection.request(
        "POST", "/2015-03-31/functions/function/invocations", json.dumps(event(message))
    )
    response = json.load(connection.getresponse())
    elapsed = time.monotonic() - start
    if response.get("statusCode") != 200 or len(FakeServices.sent) != 1:
        sys.exit(f"The bot did not answer: {response}, {FakeServices.sent}")
    return elapsed


def peak_memory_mb(container):
    """The most memory that the bot's process has used so far."""
    statuses = docker("exec", container, "sh", "-c", "cat /proc/[0-9]*/status")
    for status in re.split(r"(?m)^(?=Name:)", statuses):
        if status.startswith("Name:\tbootstrap\n"):
            return int(re.search(r"VmHWM:\s+(\d+) kB", status)[1]) / 1024
    sys.exit("The bot is not running")


def serve(tls=None):
    """Start the fake services and return their port."""
    server = ThreadingHTTPServer(("0.0.0.0", 0), FakeServices)
    if tls:
        server.socket = tls.wrap_socket(server.socket, server_side=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server.server_port


def serve_with_tls(directory):
    """Like `serve`, with TLS. Writes to `directory` the certificates that the bot must trust.

    A cold start includes a TLS connection to SSM and reading all the certificates of the
    system, which take most of its time.
    """
    certificate, key = directory / "certificate.pem", directory / "key.pem"
    subprocess.run(
        [
            "openssl", "req", "-x509", "-nodes", "-newkey", "rsa:2048", "-days", "2",
            "-subj", "/CN=services", "-addext", "subjectAltName=DNS:services",
            "-addext", "basicConstraints=critical,CA:FALSE",
            "-keyout", str(key), "-out", str(certificate),
        ],
        check=True,
        stderr=subprocess.DEVNULL,
    )  # fmt: skip
    system = docker("run", "--rm", "--entrypoint=cat", IMAGE, "/etc/pki/tls/cert.pem")
    trusted = directory / "trusted.pem"
    trusted.write_text(system + "\n" + certificate.read_text())
    trusted.chmod(0o644)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(certificate, key)
    return serve(tls)


def start_bot(package, trusted, telegram_port, ssm_port):
    container = docker(
        "run", "--detach", "--rm",
        f"--memory={MEMORY_MB}m", f"--memory-swap={MEMORY_MB}m", f"--cpus={CPUS:.3f}",
        "--add-host=services:host-gateway", "--publish=127.0.0.1::8080",
        f"--volume={package}:/var/task:ro", f"--volume={trusted}:/trusted.pem:ro",
        "--env=SSL_CERT_FILE=/trusted.pem",
        f"--env=AWS_LAMBDA_FUNCTION_MEMORY_SIZE={MEMORY_MB}",
        f"--env=AWS_LAMBDA_FUNCTION_TIMEOUT={TIMEOUT}",
        "--env=AWS_REGION=us-east-1",
        "--env=AWS_ACCESS_KEY_ID=fake", "--env=AWS_SECRET_ACCESS_KEY=fake",
        f"--env=AWS_ENDPOINT_URL_SSM=https://services:{ssm_port}",
        f"--env=CITADOR_API_URL=http://services:{telegram_port}",
        "--env=CITADOR_TOKEN_PARAMETER=/test/token",
        "--env=CITADOR_WEBHOOK_SECRET_PARAMETER=/test/webhook-secret",
        IMAGE, "bootstrap",
    )  # fmt: skip
    port = int(docker("port", container, "8080").splitlines()[0].rsplit(":", 1)[1])
    # Wait for the emulator of Lambda, which starts the bot only when it is first invoked.
    for _ in range(100):
        try:
            connection = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
            connection.request("GET", "/")
            connection.getresponse()
            return container, port
        except (OSError, http.client.HTTPException):
            time.sleep(0.1)
    sys.exit("The Lambda emulator did not start")


def main():
    if not PACKAGE.exists():
        sys.exit(f"{PACKAGE} does not exist. Build it first.")
    FakeServices.photo = PHOTO.read_bytes()
    docker("pull", "--quiet", IMAGE)
    print(f"Limits: {MEMORY_MB} MB of memory and {CPUS:.3f} vCPU")
    print(f"Package: {PACKAGE.stat().st_size / 1024 / 1024:.1f} MB")

    words = "quatro mil caracteres de uma mensagem bem comprida "
    # As many different emoji as possible, because each one is shaped and drawn once.
    emoji = "".join(chr(0x1F300 + i % 0x2D0) for i in range(2048))
    messages = {
        "/start, cold": command("/start"),
        "/start, warm": command("/start"),
        "short quote": quote("Uma frase curta."),
        "4,096 characters": quote((words * 100)[:4096]),
        "4,096 characters, 2,048 lines": quote("a\n" * 2047 + "aa"),
        "4,096 characters, longest context": quote((words * 100)[:4096], (words * 100)[:4089]),
        "short quote with emoji": quote("Uma frase curta 😀 🇧🇷"),
        "2,048 emoji, 720 different": quote(emoji),
        "1,365 emoji joined in one": quote("\u200d".join("😀" * 1365)),
    }
    with tempfile.TemporaryDirectory() as directory:
        directory = Path(directory)
        package = directory / "package"
        with zipfile.ZipFile(PACKAGE) as archive:
            archive.extractall(package)
        (package / "bootstrap").chmod(0o755)
        ssm_port = serve_with_tls(directory)
        container, port = start_bot(package, directory / "trusted.pem", serve(), ssm_port)
        try:
            for name, message in messages.items():
                elapsed = invoke(port, message)
                method, size = FakeServices.sent[0]
                print(
                    f"{name}: {elapsed * 1000:.0f} ms, {method} of {size / 1024:.0f} KB, "
                    f"peak memory {peak_memory_mb(container):.0f} MB"
                )
        except BaseException:
            print(docker("logs", container))
            raise
        finally:
            docker("stop", "--time=1", container)


main()
