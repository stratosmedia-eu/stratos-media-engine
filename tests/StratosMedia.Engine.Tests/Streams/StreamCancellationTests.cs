// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using StratosMedia.Engine.Probing;
using StratosMedia.Engine.Streams;
using StratosMedia.Engine.Tests.TestData;

namespace StratosMedia.Engine.Tests.Streams;

/// <summary>Cancellation, stream errors and many probes at once through the connector (ABI-02). No media is parsed here: the
/// bytes only have to reach the native side and the outcome has to come back as the right exception or result.</summary>
public sealed class StreamCancellationTests
{
    // Real files: the stream probe reads the whole file and fails on a bare header (the container-only probe is gone).
    private static readonly byte[] Mp4Head = Fixtures.Read("h264_aac.mp4");
    private static readonly byte[] MatroskaHead = Fixtures.Read("h264_aac.mkv");

    [Fact]
    public async Task ProbeAsync_TokenCancelledBeforeTheCall_ThrowsAndNeverReads()
    {
        using var stream = new TestStream(Mp4Head);
        using var cts = new CancellationTokenSource();
        await cts.CancelAsync();

        var act = () => MediaProbe.ProbeAsync(stream, cts.Token);

        await act.Should().ThrowAsync<OperationCanceledException>();
        stream.Reads.Should().Be(0);
    }

    [Fact]
    public async Task ProbeAsync_CancelledWhileAReadIsBlocked_EndsWithOperationCanceledAtTheNextRead()
    {
        using var entered = new ManualResetEventSlim();
        using var release = new ManualResetEventSlim();
        using var cts = CancellationTokenSource.CreateLinkedTokenSource(TestContext.Current.CancellationToken);
        using var stream = new TestStream(new byte[4096], canSeek: true)
        {
            MaxRead = 4,
            OnRead = () =>
            {
                entered.Set();
                release.Wait(TimeSpan.FromSeconds(30));
            },
        };
        var probe = MediaProbe.ProbeAsync(stream, cts.Token);
        entered.Wait(TimeSpan.FromSeconds(30), TestContext.Current.CancellationToken).Should().BeTrue("the probe is inside the first read");

        await cts.CancelAsync();
        release.Set();

        var act = async () => await probe;
        await act.Should().ThrowAsync<OperationCanceledException>();
        stream.Reads.Should().Be(1, "the engine does not read again once the token is cancelled");
    }

    [Fact]
    public async Task ProbeAsync_CancelledAfterItCompleted_ChangesNothing()
    {
        using var stream = new TestStream(Mp4Head);
        using var cts = new CancellationTokenSource();
        var info = await MediaProbe.ProbeAsync(stream, cts.Token);

        var act = () => cts.CancelAsync();

        await act.Should().NotThrowAsync();
        info.Media!.Container.Should().Be(ContainerFormat.Mp4);
    }

    [Fact]
    public void Cancel_IsSticky_EveryLaterOperationOfTheStreamIsCancelled()
    {
        using var stream = new TestStream(Mp4Head);
        using var engineStream = EngineStream.Create(stream, CancellationToken.None);
        engineStream.Cancel();

        var read = () => engineStream.Read(new byte[8]);
        var probe = () => engineStream.Probe();

        read.Should().Throw<SmeException>().Where(e => e.Status == SmeStatus.Cancelled);
        probe.Should().Throw<SmeException>().Where(e => e.Status == SmeStatus.Cancelled);
        stream.Reads.Should().Be(0, "a cancelled stream does not call back");
    }

    [Fact]
    public async Task ProbeAsync_ReadFailsOnTheThirdRead_RethrowsTheOriginalExceptionObject()
    {
        var failure = new IOException("network dropped");
        using var stream = new TestStream(new byte[4096], canSeek: true) { MaxRead = 4, ThrowOnRead = failure, ThrowOnReadNumber = 3 };

        var act = () => MediaProbe.ProbeAsync(stream, TestContext.Current.CancellationToken);

        var thrown = await act.Should().ThrowAsync<IOException>();
        thrown.Which.Should().BeSameAs(failure, "the callback keeps the exception and the connector rethrows it, not a copy");
        stream.Reads.Should().Be(3);
    }

    [Fact]
    public async Task ProbeAsync_SeekFails_RethrowsTheOriginalException()
    {
        using var stream = new TestStream(Mp4Head) { Position = 5, ThrowOnSeek = new NotSupportedException("no seeking today") };

        var act = () => MediaProbe.ProbeAsync(stream, TestContext.Current.CancellationToken);

        await act.Should().ThrowAsync<NotSupportedException>().WithMessage("no seeking today");
    }

    [Fact]
    public async Task ProbeAsync_ReadThrowsOperationCanceled_IsReportedAsCancellationNotAsIoError()
    {
        using var stream = new TestStream(Mp4Head) { ThrowOnRead = new OperationCanceledException() };

        var act = () => MediaProbe.ProbeAsync(stream, TestContext.Current.CancellationToken);

        await act.Should().ThrowAsync<SmeException>().Where(e => e.Status == SmeStatus.Cancelled);
    }

    [Fact]
    public void Create_NullOrUnreadableStream_ThrowsBeforeAnyNativeCall()
    {
        var nullStream = () => EngineStream.Create(null!, CancellationToken.None);
        using var writeOnly = new WriteOnlyStream();
        var unreadable = () => EngineStream.Create(writeOnly, CancellationToken.None);

        nullStream.Should().Throw<ArgumentNullException>();
        unreadable.Should().Throw<ArgumentException>();
    }

    [Fact]
    public async Task ProbeAsync_ManyAtOnce_EachGetsItsOwnResultOrItsOwnCancellation()
    {
        var cancelled = Enumerable.Range(0, 8).Select(_ => new CancellationTokenSource()).ToArray();
        var valid = Enumerable.Range(0, 24).Select(i => (Stream: new TestStream(i % 2 == 0 ? Mp4Head : MatroskaHead, canSeek: true), Expected: i % 2 == 0 ? ContainerFormat.Mp4 : ContainerFormat.Matroska)).ToArray();
        var blocked = cancelled.Select(_ => new ManualResetEventSlim()).ToArray();
        var cancelledStreams = cancelled.Select((_, i) => new TestStream(new byte[4096], canSeek: true)
        {
            MaxRead = 4,
            OnRead = () =>
            {
                blocked[i].Wait(TimeSpan.FromSeconds(30));
            },
        }).ToArray();

        var good = valid.Select(v => MediaProbe.ProbeAsync(v.Stream, TestContext.Current.CancellationToken)).ToArray();
        var bad = cancelled.Select((cts, i) => MediaProbe.ProbeAsync(cancelledStreams[i], cts.Token)).ToArray();
        foreach (var cts in cancelled)
        {
            await cts.CancelAsync();
        }

        foreach (var gate in blocked)
        {
            gate.Set();
        }

        var results = await Task.WhenAll(good);
        results.Select(r => r.Media!.Container).Should().Equal(valid.Select(v => v.Expected));
        foreach (var task in bad)
        {
            var act = async () => await task;
            await act.Should().ThrowAsync<OperationCanceledException>();
        }

        foreach (var item in valid)
        {
            item.Stream.Dispose();
        }

        foreach (var item in cancelledStreams)
        {
            item.Dispose();
        }

        foreach (var item in blocked)
        {
            item.Dispose();
        }

        foreach (var item in cancelled)
        {
            item.Dispose();
        }
    }

    private sealed class WriteOnlyStream : MemoryStream
    {
        public override bool CanRead => false;
    }
}
