// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Collections.Concurrent;
using System.Runtime.CompilerServices;
using StratosMedia.Engine.Streams;
using StratosMedia.Engine.Tests.Streams;

namespace StratosMedia.Engine.Tests.Interop;

/// <summary>Native handles are owned by safe handles: freed once on every path, never leaked, never used after free (ABI-01, ABI-02).</summary>
[Collection("SmeLog")]
public sealed class HandleLifetimeTests : IDisposable
{
    private static readonly byte[] Mp4Head = [0, 0, 0, 0x18, (byte)'f', (byte)'t', (byte)'y', (byte)'p', (byte)'i', (byte)'s', (byte)'o', (byte)'m'];

    public void Dispose() => SmeLog.SetHandler(null);

    [Fact]
    public void Create_ThousandContexts_EachIsFreedExactlyOnceWhenDisposed()
    {
        var messages = new ConcurrentQueue<string>();
        SmeLog.SetHandler((_, message) => messages.Enqueue(message), SmeLogLevel.Debug);
        var ids = new List<ulong>();

        for (var i = 0; i < 1000; i++)
        {
            using var context = SmeContext.Create();
            ids.Add(context.Id);
        }

        ids.Distinct().Should().HaveCount(1000, "ids are never reused");
        var freed = messages.Where(m => m.EndsWith(" freed", StringComparison.Ordinal)).ToHashSet();
        ids.Should().OnlyContain(id => freed.Contains($"context {id} freed"));
        messages.Count(m => ids.Any(id => m == $"context {id} freed")).Should().Be(1000, "no handle is freed twice");
    }

    [Fact]
    public void Create_AbandonedWithoutDispose_IsFreedByTheFinalizer()
    {
        var messages = new ConcurrentQueue<string>();
        SmeLog.SetHandler((_, message) => messages.Enqueue(message), SmeLogLevel.Debug);
        var id = CreateAndAbandon();

        for (var attempt = 0; attempt < 20 && !messages.Contains($"context {id} freed"); attempt++)
        {
            GC.Collect();
            GC.WaitForPendingFinalizers();
        }

        messages.Should().Contain($"context {id} freed");
    }

    [Fact]
    public async Task Create_ManyThreads_GetDistinctIdsAndNoErrors()
    {
        var ids = new ConcurrentBag<ulong>();
        var tasks = Enumerable.Range(0, 8).Select(_ => Task.Factory.StartNew(
            () =>
            {
                for (var i = 0; i < 250; i++)
                {
                    using var context = SmeContext.Create();
                    ids.Add(context.Id);
                }
            },
            CancellationToken.None,
            TaskCreationOptions.LongRunning,
            TaskScheduler.Default));

        await Task.WhenAll(tasks);

        ids.Distinct().Should().HaveCount(2000);
    }

    [Fact]
    public void EngineStream_Disposed_ReleasesTheCallersStreamForCollection()
    {
        var weak = CreateAndDisposeEngineStream();

        for (var attempt = 0; attempt < 20 && IsAlive(weak); attempt++)
        {
            GC.Collect();
            GC.WaitForPendingFinalizers();
        }

        IsAlive(weak).Should().BeFalse("the pinned callback state is freed with the native stream");
    }

    [Fact]
    public void EngineStream_DisposedTwice_AndCancelledAfterDispose_DoNothing()
    {
        using var stream = new TestStream(Mp4Head);
        var engineStream = EngineStream.Create(stream, CancellationToken.None);

        engineStream.Dispose();
        var act = () =>
        {
            engineStream.Dispose();
            engineStream.Cancel();
        };

        act.Should().NotThrow();
    }

    [Fact]
    public void EngineStream_ClosedEarly_StopsReadingAndLeavesTheCallersStreamOpen()
    {
        using var stream = new TestStream(new byte[4096], canSeek: false) { MaxRead = 100 };
        var engineStream = EngineStream.Create(stream, CancellationToken.None);
        var buffer = new byte[100];
        engineStream.Read(buffer).Should().Be(100);
        var readsBefore = stream.Reads;

        engineStream.Dispose();

        stream.Reads.Should().Be(readsBefore, "no callback runs after the free returns");
        stream.CanRead.Should().BeTrue("the engine never closes a stream it was given");
        stream.Position.Should().Be(100);
    }

    [Fact]
    public async Task EngineStream_DisposedWhileProbeIsInFlight_DefersTheFreeAndTheProbeEndsCancelled()
    {
        using var entered = new ManualResetEventSlim();
        using var release = new ManualResetEventSlim();
        using var stream = new TestStream(new byte[4096], canSeek: true)
        {
            MaxRead = 4,
            OnRead = () =>
            {
                entered.Set();
                release.Wait(TimeSpan.FromSeconds(30));
            },
        };
        var engineStream = EngineStream.Create(stream, CancellationToken.None);
        var probe = Task.Run(engineStream.Probe, TestContext.Current.CancellationToken);
        entered.Wait(TimeSpan.FromSeconds(30), TestContext.Current.CancellationToken).Should().BeTrue("the probe reached the first read");

        // The safe handle keeps the native stream alive while the call is in flight; cancelling makes the next read fail.
        engineStream.Cancel();
        engineStream.Dispose();
        release.Set();

        var act = async () => await probe;
        (await act.Should().ThrowAsync<SmeException>()).Where(e => e.Status == SmeStatus.Cancelled);
        stream.Reads.Should().Be(1, "no callback runs after the cancelled read returned");
    }

    /// <summary>Checks a weak reference without leaving a strong one in the caller's frame (an unoptimised frame would keep it).</summary>
    [MethodImpl(MethodImplOptions.NoInlining)]
    private static bool IsAlive(WeakReference<TestStream> weak) => weak.TryGetTarget(out _);

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static ulong CreateAndAbandon()
    {
        var context = SmeContext.Create();
        return context.Id;
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static WeakReference<TestStream> CreateAndDisposeEngineStream()
    {
        var stream = new TestStream(Mp4Head);
        var engineStream = EngineStream.Create(stream, CancellationToken.None);
        engineStream.Dispose();
        return new WeakReference<TestStream>(stream);
    }
}
