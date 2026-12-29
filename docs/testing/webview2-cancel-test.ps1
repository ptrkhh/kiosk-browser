# Shows how WebView2 reports a cancelled page load, and compares three ways to handle it
# (finding 30 in docs/2026-12-29-audit.md). It does not start or change the kiosk app.
# Run in Windows PowerShell, takes about a minute:
#   powershell -ExecutionPolicy Bypass -File webview2-cancel-test.ps1
# It downloads Microsoft's WebView2 library and keeps all files in %TEMP%\kiosk-webview2-test.
#Requires -PSEdition Desktop
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$dir = Join-Path $env:TEMP 'kiosk-webview2-test'
New-Item -ItemType Directory -Force $dir | Out-Null
if (!(Test-Path "$dir\WebView2Loader.dll")) {
    [Net.ServicePointManager]::SecurityProtocol = 'Tls12'
    $id = 'microsoft.web.webview2'; $v = '1.0.4443.33'
    Invoke-WebRequest -UseBasicParsing "https://api.nuget.org/v3-flatcontainer/$id/$v/$id.$v.nupkg" -OutFile "$dir\pkg.zip"
    Expand-Archive -Force "$dir\pkg.zip" "$dir\pkg"
    Copy-Item "$dir\pkg\lib\net462\*.dll" $dir
    Copy-Item "$dir\pkg\runtimes\win-x64\native\WebView2Loader.dll" $dir
}
$code = @'
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Forms;
using Microsoft.Web.WebView2.Core;
using Microsoft.Web.WebView2.WinForms;

// The test website (127.0.0.1) and the stand-in for the app's own error page (127.0.0.2).
static class Server {
    const string Slow = "<a href='/slow' style='position:fixed;left:0;top:0;width:200px;height:100vh;background:#cde'>slow link</a>";
    const string Fast = "<a href='/ok' style='position:fixed;left:200px;top:0;width:200px;height:100vh;background:#dec'>fast link</a>";
    const string File = "<a href='/file' style='position:fixed;left:400px;top:0;width:200px;height:100vh;background:#edc'>download</a>";
    const string Img = "<img src='/slowimg'>";
    static readonly Dictionary<string, string> Pages = new Dictionary<string, string> {
        { "/links", Slow + Fast + File }, { "/file", "file" },
        { "/busy", Fast + Img },
        { "/redirect", Img + "<script>setTimeout(function(){location.href='/ok'},300)</script>" },
        { "/stop", Img + "<script>setTimeout(function(){window.stop()},300)</script>" },
        { "/expired-slow", "expired<script>onload=function(){setTimeout(function(){location.href='/slow'},0)}</script>" },
        { "/expired-busy", "expired<script>onload=function(){setTimeout(function(){location.href='/busy'},0)}</script>" },
        { "/error.html", "<h1>error page</h1>" }, { "/ok", "ok" }, { "/slow", "slow" }, { "/slowimg", "" } };
    public static int Port;

    public static void Start() {
        var site = new TcpListener(IPAddress.Parse("127.0.0.1"), 0);
        site.Start();
        Port = ((IPEndPoint)site.LocalEndpoint).Port;
        var app = new TcpListener(IPAddress.Parse("127.0.0.2"), Port);
        app.Start();
        foreach (var l in new[] { site, app }) {
            var listener = l;
            new Thread(() => { while (true) { var c = listener.AcceptTcpClient(); new Thread(() => Serve(c)) { IsBackground = true }.Start(); } }) { IsBackground = true }.Start();
        }
    }
    static void Serve(TcpClient c) {
        try {
            using (c) {
                var s = c.GetStream();
                var r = new StreamReader(s);
                var first = r.ReadLine();
                if (first == null) return;
                while (!string.IsNullOrEmpty(r.ReadLine())) { }
                var path = first.Split(' ')[1];
                if (path.StartsWith("/slow")) Thread.Sleep(1500);
                string body;
                var found = Pages.TryGetValue(path, out body);
                var status = path.StartsWith("/expired") ? "403 Forbidden" : found ? "200 OK" : "404 Not Found";
                var b = Encoding.ASCII.GetBytes("HTTP/1.1 " + status + "\r\nContent-Type: " + (path == "/file" ? "application/octet-stream" : "text/html") + "\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: "
                    + (body ?? "").Length + "\r\n\r\n" + (body ?? ""));
                s.Write(b, 0, b.Length);
            }
        } catch (IOException) { } catch (SocketException) { }
    }
}

// Applies the three rules to the same events. "Online" is what the kiosk would believe.
class Judge {
    // WebView2 159 reports a cancelled load as 9. Microsoft's docs say 14.
    static bool IsCancelCode(int code) { return code == 9 || code == 14; }
    public class Rule { public string Name; public bool Online, FalseFailure; public string Sent; }
    public readonly Rule[] Rules = { new Rule { Name = "today" }, new Rule { Name = "source" }, new Rule { Name = "new" } };
    public readonly Dictionary<ulong, string> Urls = new Dictionary<ulong, string>();
    readonly Dictionary<ulong, bool> shown = new Dictionary<ulong, bool>(); // value: it is the browser's error page
    public readonly List<string> Codes = new List<string>();
    public string Order;
    bool waitingForNewer;
    ulong lastStarted;

    public static bool IsSite(string uri) { return uri != null && uri.StartsWith("http://127.0.0.1:"); }
    public void Reset(bool online) {
        foreach (var r in Rules) { r.Online = online; r.FalseFailure = false; r.Sent = ""; }
        Codes.Clear(); Order = "-"; waitingForNewer = false;
    }
    public void Starting(ulong id, string uri) {
        if (waitingForNewer) { Order = "old load ended first"; waitingForNewer = false; }
        Urls[id] = uri;
        lastStarted = id;
    }
    public void Loading(ulong id, bool errorPage) { shown[id] = errorPage; }
    // Returns what the new rule sends.
    public string Completed(ulong id, bool ok, int code, int http, string source) {
        string uri;
        Urls.TryGetValue(id, out uri);
        Urls.Remove(id);
        bool errorPage;
        var wasShown = shown.TryGetValue(id, out errorPage);
        shown.Remove(id);
        // Not "is a newer load still running": it can complete before the cancelled one is reported.
        var newer = id != lastStarted;
        // A real failure shows the browser's error page, a cancelled load does not.
        var cancel = !ok && IsCancelCode(code) && !errorPage;
        if (!ok && http < 400) {
            Codes.Add(code.ToString());
            if (newer) Order = "new load started first"; else waitingForNewer = true;
        }
        if (!IsSite(uri)) return null;
        var result = ok ? "loaded" : !cancel ? "failed" : wasShown && !newer ? "loaded" : null;
        Send(Rules[0], ok ? "loaded" : "failed", cancel);
        Send(Rules[1], ok ? "loaded" : !cancel ? "failed" : IsSite(source) ? "loaded" : null, cancel);
        Send(Rules[2], result, cancel);
        return result;
    }
    static void Send(Rule r, string what, bool cancel) {
        if (what == null) return;
        r.Sent += what + " ";
        r.Online = what == "loaded";
        if (what == "failed" && cancel) r.FalseFailure = true;
    }
    // Bad: the kiosk believes something other than what is on screen, a cancelled load would have
    // replaced a working site, or a real failure was missed.
    public string Verdict(Rule r, bool siteOnScreen, bool errorCase) {
        return r.Online != siteOnScreen || (errorCase ? !r.Sent.Contains("failed") : r.FalseFailure) ? "BAD" : "ok";
    }
}

class Test : Form {
    readonly WebView2 web = new WebView2 { Dock = DockStyle.Fill };
    readonly Judge judge = new Judge();
    readonly List<string> table = new List<string>();
    readonly System.Diagnostics.Stopwatch clock = new System.Diagnostics.Stopwatch();
    string site, app;
    int errorPageDelay = -1;
    bool log;

    [STAThread]
    static void Main() { Server.Start(); Application.Run(new Test()); }

    Test() {
        Text = "WebView2 cancelled load test"; Width = 900; Height = 600; TopMost = true;
        Controls.Add(web);
        Load += async (s, e) => {
            try { await RunAll(); } catch (Exception x) { Console.WriteLine("TEST FAILED TO RUN: " + x); }
            Close();
        };
    }
    void Log(string text) { if (log) Console.WriteLine("  {0,5} ms  {1}", clock.ElapsedMilliseconds, text); }

    async Task RunAll() {
        site = "http://127.0.0.1:" + Server.Port; app = "http://127.0.0.2:" + Server.Port;
        var profile = Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "profile");
        var env = await CoreWebView2Environment.CreateAsync(null, profile, null);
        await web.EnsureCoreWebView2Async(env);
        Console.WriteLine("WebView2 " + env.BrowserVersionString + " on " + Environment.OSVersion);
        var core = web.CoreWebView2;
        core.NavigationStarting += (s, e) => { Log("start     #" + e.NavigationId + " " + e.Uri); judge.Starting(e.NavigationId, e.Uri); };
        core.ContentLoading += (s, e) => { Log("on screen #" + e.NavigationId + (e.IsErrorPage ? " (browser error page)" : "")); judge.Loading(e.NavigationId, e.IsErrorPage); };
        core.NavigationCompleted += async (s, e) => {
            var code = (int)e.WebErrorStatus;
            Log("completed #" + e.NavigationId + (e.IsSuccess ? " ok" : " FAILED code " + code + " " + e.WebErrorStatus + ", http " + e.HttpStatusCode) + ", Source " + core.Source);
            var result = judge.Completed(e.NavigationId, e.IsSuccess, code, e.HttpStatusCode, core.Source);
            if (errorPageDelay >= 0 && result == "failed") {
                var delay = errorPageDelay; errorPageDelay = -1;
                if (delay > 0) await Task.Delay(delay);
                Log("the app opens its error page");
                core.Navigate(app + "/error.html");
            }
        };

        core.DownloadStarting += (s, e) => { Log("download blocked, as the kiosk does"); e.Cancel = true; };
        core.GetDevToolsProtocolEventReceiver("Fetch.requestPaused").DevToolsProtocolEventReceived += async (s, e) => {
            var request = Regex.Match(e.ParameterObjectAsJson, "\"requestId\"\\s*:\\s*\"([^\"]+)\"").Groups[1].Value;
            Log("the connection breaks");
            await core.CallDevToolsProtocolMethodAsync("Fetch.failRequest", "{\"requestId\":\"" + request + "\",\"errorReason\":\"ConnectionAborted\"}");
        };

        await Case("1 same link tapped twice", true, -1, async () => { await Tap(100); await Task.Delay(300); await Tap(100); });
        await Case("2 other link tapped before first loads", true, -1, async () => { await Tap(100); await Task.Delay(300); await Tap(300); });
        await Case("3 one tap while an image loads", false, -1, async () => { core.Navigate(site + "/busy"); await Task.Delay(500); await Tap(300); });
        await Case("4 page redirects while an image loads", false, -1, () => Go("/redirect"));
        await Case("5 page calls window.stop()", false, -1, () => Go("/stop"));
        await Case("6 two retries overlap", false, -1, async () => { core.Navigate(site + "/slow"); await Task.Delay(300); core.Navigate(site + "/slow"); });
        await Case("7 expired page redirects, error page at once", true, 0, () => Go("/expired-slow"));
        await Case("8 same, error page after 50 ms", true, 50, () => Go("/expired-slow"));
        await Case("9 same, login page already on screen", true, 200, () => Go("/expired-busy"));
        await Case("10 download link", true, -1, () => Tap(500));
        await Case("11 real failure: the connection breaks", true, 0, async () => {
            await core.CallDevToolsProtocolMethodAsync("Fetch.enable", "{\"patterns\":[{\"urlPattern\":\"*/slow\"}]}");
            await Tap(100);
            await Task.Delay(700);
            await core.CallDevToolsProtocolMethodAsync("Fetch.disable", "{}");
        });

        Console.WriteLine("\nRESULT\n{0,-46}{1,-7}{2,-8}{3,-5}{4,-7}{5}", "case", "today", "Source", "new", "codes", "order");
        foreach (var line in table) Console.WriteLine(line);
        Console.WriteLine("\nCodes: 9 = ConnectionAborted, 14 = OperationCanceled, - = no load was cut off");
    }
    Task Go(string path) { web.CoreWebView2.Navigate(site + path); return Task.Delay(700); }

    // A real browser click, sent through the DevTools protocol.
    async Task Tap(int x) {
        Log("tap");
        foreach (var type in new[] { "mousePressed", "mouseReleased" })
            await web.CoreWebView2.CallDevToolsProtocolMethodAsync("Input.dispatchMouseEvent",
                "{\"type\":\"" + type + "\",\"x\":" + x + ",\"y\":100,\"button\":\"left\",\"clickCount\":1}");
    }
    async Task Settle() {
        await Task.Delay(400);
        for (var i = 0; i < 60 && judge.Urls.Count > 0; i++) await Task.Delay(100);
        await Task.Delay(200);
    }
    async Task Case(string name, bool online, int errorDelay, Func<Task> act) {
        log = false;
        web.CoreWebView2.Navigate(online ? site + "/links" : app + "/error.html");
        await Settle();
        Console.WriteLine("\n" + name + (online ? "" : " (retry from the error page)"));
        judge.Reset(online); errorPageDelay = errorDelay; log = true; clock.Restart();
        await act();
        await Settle();
        var onSite = Judge.IsSite(web.CoreWebView2.Source);
        Log("END on screen: " + web.CoreWebView2.Source);
        foreach (var r in judge.Rules) Log("rule " + r.Name + " sent: " + (r.Sent == "" ? "nothing" : r.Sent) + "-> kiosk believes " + (r.Online ? "site" : "error page"));
        var v = judge.Rules.Select(r => judge.Verdict(r, onSite, errorDelay >= 0)).ToArray();
        table.Add(string.Format("{0,-46}{1,-7}{2,-8}{3,-5}{4,-7}{5}", name, v[0], v[1], v[2], judge.Codes.Count == 0 ? "-" : string.Join(",", judge.Codes), judge.Order));
    }
}
'@
$exe = "$dir\test.exe"
Remove-Item $exe -ErrorAction SilentlyContinue
Add-Type -TypeDefinition $code -OutputAssembly $exe -OutputType ConsoleApplication -IgnoreWarnings -ReferencedAssemblies 'System.Core', 'System.Drawing', 'System.Windows.Forms', "$dir\Microsoft.Web.WebView2.Core.dll", "$dir\Microsoft.Web.WebView2.WinForms.dll"
& $exe | Tee-Object "$dir\result.txt"
"Saved to $dir\result.txt"
