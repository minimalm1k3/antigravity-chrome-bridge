$ErrorActionPreference = "Stop"
$extRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$chrome = "$env:ProgramFiles\Google\Chrome\Application\chrome.exe"
if (-not (Test-Path $chrome)) {
    throw "Chrome executable not found at $chrome"
}

$runnerPy = @"
import http.server, json, os, shutil, socketserver, subprocess, sys, tempfile, threading

ext_root = sys.argv[1]
chrome = sys.argv[2]
os.chdir(ext_root)

done_event = threading.Event()
report_box = {}

class Handler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, format, *args):
        pass
    def end_headers(self):
        self.send_header('Cache-Control', 'no-store')
        super().end_headers()
    def do_POST(self):
        if self.path == '/__test_report':
            length = int(self.headers.get('Content-Length', '0'))
            body = self.rfile.read(length).decode('utf-8', errors='replace')
            report_box['data'] = json.loads(body)
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b'ok')
            done_event.set()
            return
        self.send_response(404)
        self.end_headers()

httpd = socketserver.TCPServer(('127.0.0.1', 0), Handler)
port = httpd.server_address[1]
srv_thread = threading.Thread(target=httpd.serve_forever, daemon=True)
srv_thread.start()

profile_dir = tempfile.mkdtemp(prefix='agy_ext_test_')
proc = None
try:
    url = f'http://127.0.0.1:{port}/tests/run_tests.html'
    proc = subprocess.Popen(
        [
            chrome,
            '--headless=new',
            '--disable-gpu',
            '--no-sandbox',
            '--disable-extensions',
            f'--user-data-dir={profile_dir}',
            url,
        ],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    if not done_event.wait(timeout=15):
        print('ERROR: Timed out waiting for headless Chrome test report', flush=True)
        sys.exit(1)
    data = report_box['data']
    print(data.get('text', ''), flush=True)
    sys.exit(0 if data.get('status') == 'PASS' else 1)
finally:
    if proc and proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=3)
        except Exception:
            proc.kill()
    httpd.shutdown()
    httpd.server_close()
    shutil.rmtree(profile_dir, ignore_errors=True)
"@

$tmpPy = Join-Path $env:TEMP "agy_ext_runner_$([guid]::NewGuid().ToString('N')).py"
Set-Content -Path $tmpPy -Value $runnerPy -Encoding UTF8
try {
    & python $tmpPy $extRoot $chrome
    exit $LASTEXITCODE
} finally {
    Remove-Item -Force -ErrorAction SilentlyContinue $tmpPy
}
