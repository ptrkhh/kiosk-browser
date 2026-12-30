# Webview memory-cap release note

The health sampler reports `health.sample.webview_rss_mb` as the sum of the memory of the
supervised process's descendants: on Linux what is in the RAM, on Windows their private memory, because
Windows takes away the RAM that a page does not touch any more. When
`max_webview_mem_mb` is non-zero, five consecutive samples strictly
over the cap exit with code 80; the surviving launcher records the restart and
restarts the app. A sample at or below the cap resets the consecutive run.

The default is 1500 MB. To choose your own, look at `webview_rss_mb` in the logs of a normal week and
take about twice the highest value, from 256 to 8192; `0` turns the limit off.

[`test-memory.ps1`](../../packaging/windows/test-memory.ps1) runs every night on Windows: a plain page
must stay below half of the default, a page that keeps using more memory must cause a restart with
code 80, and the nightly reload must free the memory without a restart.
