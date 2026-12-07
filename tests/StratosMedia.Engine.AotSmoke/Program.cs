// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using StratosMedia.Engine;
using StratosMedia.Engine.Probing;

// Exercises each managed entry point that reaches native code: hello, the log callback and a probe through a Stream
// (the read and seek callbacks). Exit code 0 only when every step behaves; any failure prints why.
var failures = new List<string>();

var hello = EngineInfo.Hello("aot");
if (!hello.Contains("aot", StringComparison.Ordinal))
{
    failures.Add($"hello did not echo the name: '{hello}'");
}

if (!EngineInfo.IsNativeCompatible)
{
    failures.Add($"native ABI {EngineInfo.NativeAbiVersion} is not the one the managed side expects");
}

var logged = 0;
SmeLog.SetHandler((_, _) => Interlocked.Increment(ref logged), SmeLogLevel.Debug);
using (SmeContext.Create())
{
}

if (Volatile.Read(ref logged) == 0)
{
    failures.Add("the native log callback was never called");
}


var fixture = Path.Combine(AppContext.BaseDirectory, "h264_aac.mp4");
using (var stream = File.OpenRead(fixture))
{
    var result = await MediaProbe.ProbeAsync(stream, CancellationToken.None);
    if (!result.IsSuccess || result.Media is null)
    {
        failures.Add($"probe failed: {result.Problem}");
    }
    else if (result.Media.Streams.Count == 0)
    {
        failures.Add("probe found no streams");
    }
}

SmeLog.SetHandler(null);

foreach (var failure in failures)
{
    Console.Error.WriteLine($"FAIL: {failure}");
}

Console.WriteLine(failures.Count == 0 ? $"AOT smoke ok ({hello}; {logged} log messages)" : "AOT smoke failed");
return failures.Count == 0 ? 0 : 1;
