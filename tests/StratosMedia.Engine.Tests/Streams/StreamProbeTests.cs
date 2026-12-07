// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Diagnostics;
using StratosMedia.Engine.Probing;
using StratosMedia.Engine.Streams;
using StratosMedia.Engine.Tests.TestData;

namespace StratosMedia.Engine.Tests.Streams;

/// <summary>ABI-02 through the connector: .NET streams into the Rust engine, cancellation, early close, errors.</summary>
public sealed class StreamProbeTests
{
    private static readonly byte[] Mp4Head = [0, 0, 0, 0x18, (byte)'f', (byte)'t', (byte)'y', (byte)'p', (byte)'i', (byte)'s', (byte)'o', (byte)'m'];

    [Fact]
    public void Probe_CancelledDuringRead_ThrowsOperationCanceled()
    {
        using var cts = new CancellationTokenSource();
        using var stream = new TestStream(Fixtures.Read("h264_aac.mp4")) { OnRead = cts.Cancel, MaxRead = 8 };
        using var engineStream = EngineStream.Create(stream, cts.Token);

        var act = () => engineStream.Probe();

        act.Should().Throw<OperationCanceledException>();
        stream.Reads.Should().Be(1, "the engine stops at the next read or seek after the cancellation");
    }

    [Fact]
    public async Task ProbeAsync_StreamThrows_RethrowsOriginalException()
    {
        using var stream = new TestStream(Mp4Head) { ThrowOnRead = new IOException("disk gone") };

        var act = () => MediaProbe.ProbeAsync(stream, TestContext.Current.CancellationToken);

        await act.Should().ThrowAsync<IOException>().WithMessage("disk gone");
    }

    [Fact]
    public void Cancel_BeforeProbe_ThrowsSmeExceptionCancelled()
    {
        using var stream = new TestStream(Mp4Head);
        using var engineStream = EngineStream.Create(stream, CancellationToken.None);
        engineStream.Cancel();

        var act = () => engineStream.Probe();

        act.Should().Throw<SmeException>().Where(e => e.Status == SmeStatus.Cancelled);
    }

    [Fact]
    public void Read_AfterDispose_ThrowsObjectDisposed()
    {
        using var stream = new TestStream(Mp4Head);
        var engineStream = EngineStream.Create(stream, CancellationToken.None);
        engineStream.Dispose();

        var act = () => engineStream.Read(new byte[16]);

        act.Should().Throw<ObjectDisposedException>();
    }

    [Fact]
    public void Read_64MiB_ThroughBoundary_ReportsThroughput()
    {
        const int size = 64 * 1024 * 1024;
        var data = new byte[size];
        new Random(42).NextBytes(data);
        using var stream = new TestStream(data, canSeek: false);
        using var engineStream = EngineStream.Create(stream, CancellationToken.None);
        var buffer = new byte[StreamSource.MaxChunk];
        var same = true;

        var watch = Stopwatch.StartNew();
        long total = 0;
        int count;
        while ((count = engineStream.Read(buffer)) > 0)
        {
            same &= buffer.AsSpan(0, count).SequenceEqual(data.AsSpan((int)total, count));
            total += count;
        }

        watch.Stop();

        total.Should().Be(size);
        same.Should().BeTrue("every byte arrives unchanged");
        var mbPerSecond = size / 1048576.0 / watch.Elapsed.TotalSeconds;
        TestContext.Current.TestOutputHelper?.WriteLine(
            $"ABI-02 throughput: {size / 1048576} MiB in {watch.Elapsed.TotalMilliseconds:F1} ms = {mbPerSecond:F0} MiB/s ({1000.0 * watch.Elapsed.TotalMilliseconds / (size / 1048576.0):F1} us per MiB, 1 MiB reads, compare included)");
    }
}
