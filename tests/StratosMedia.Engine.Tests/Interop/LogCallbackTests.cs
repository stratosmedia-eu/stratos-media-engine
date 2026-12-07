// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Collections.Concurrent;

namespace StratosMedia.Engine.Tests.Interop;

/// <summary>The process-wide log callback through the connector (ABI-01): replacement, filtering, many threads, removal under load.</summary>
[Collection("SmeLog")]
public sealed class LogCallbackTests : IDisposable
{
    public void Dispose() => SmeLog.SetHandler(null);

    [Fact]
    public void SetHandler_Second_ReplacesTheFirst()
    {
        var first = new ConcurrentQueue<string>();
        var second = new ConcurrentQueue<string>();
        SmeLog.SetHandler((_, message) => first.Enqueue(message), SmeLogLevel.Debug);
        SmeLog.SetHandler((_, message) => second.Enqueue(message), SmeLogLevel.Debug);

        using var context = SmeContext.Create();

        second.Should().Contain($"context {context.Id} created");
        first.Should().NotContain($"context {context.Id} created");
    }

    [Theory]
    [InlineData(SmeLogLevel.Error)]
    [InlineData(SmeLogLevel.Warning)]
    [InlineData(SmeLogLevel.Info)]
    public void SetHandler_LessDetailedThanDebug_NeverSeesContextMessages(SmeLogLevel minimum)
    {
        var received = new ConcurrentQueue<(SmeLogLevel Level, string Message)>();
        SmeLog.SetHandler((level, message) => received.Enqueue((level, message)), minimum);

        ulong id;
        using (var context = SmeContext.Create())
        {
            id = context.Id;
        }

        received.Should().NotContain(r => r.Message.StartsWith($"context {id} ", StringComparison.Ordinal));
    }

    [Theory]
    [InlineData(SmeLogLevel.Debug)]
    [InlineData(SmeLogLevel.Trace)]
    public void SetHandler_AtLeastAsDetailedAsDebug_SeesContextMessagesAtDebugLevel(SmeLogLevel minimum)
    {
        var received = new ConcurrentQueue<(SmeLogLevel Level, string Message)>();
        SmeLog.SetHandler((level, message) => received.Enqueue((level, message)), minimum);

        ulong id;
        using (var context = SmeContext.Create())
        {
            id = context.Id;
        }

        received.Should().Contain((SmeLogLevel.Debug, $"context {id} created"));
        received.Should().Contain((SmeLogLevel.Debug, $"context {id} freed"));
    }

    [Fact]
    public async Task SetHandler_ManyThreads_EveryMessageArrivesOnceAndInOrderPerContext()
    {
        var messages = new ConcurrentQueue<string>();
        SmeLog.SetHandler((_, message) => messages.Enqueue(message), SmeLogLevel.Debug);
        var ids = new ConcurrentBag<ulong>();

        await Task.WhenAll(Enumerable.Range(0, 8).Select(_ => Task.Factory.StartNew(
            () =>
            {
                for (var i = 0; i < 100; i++)
                {
                    using var context = SmeContext.Create();
                    ids.Add(context.Id);
                }
            },
            CancellationToken.None,
            TaskCreationOptions.LongRunning,
            TaskScheduler.Default)));

        var all = messages.ToArray();
        foreach (var id in ids)
        {
            var created = Array.IndexOf(all, $"context {id} created");
            var freed = Array.IndexOf(all, $"context {id} freed");
            created.Should().BeGreaterThanOrEqualTo(0);
            freed.Should().BeGreaterThan(created, "a context is created before it is freed");
            all.Count(m => m == $"context {id} created").Should().Be(1);
            all.Count(m => m == $"context {id} freed").Should().Be(1);
        }
    }

    [Fact]
    public void SetHandler_HandlerThrowsOnce_LaterMessagesStillArrive()
    {
        var received = new ConcurrentQueue<string>();
        var first = true;
        SmeLog.SetHandler(
            (_, message) =>
            {
                if (first)
                {
                    first = false;
                    throw new InvalidOperationException("only the first message fails");
                }

                received.Enqueue(message);
            },
            SmeLogLevel.Debug);

        using var context = SmeContext.Create();
        context.Dispose();

        SmeLog.LastHandlerException.Should().BeOfType<InvalidOperationException>();
        received.Should().NotBeEmpty("the failing call did not switch the callback off");
    }

    [Fact]
    public async Task SetHandler_ChangedAndRemovedWhileThreadsLog_NeverThrowsOrCrashes()
    {
        using var stop = new CancellationTokenSource();
        var workers = Enumerable.Range(0, 4).Select(_ => Task.Factory.StartNew(
            () =>
            {
                while (!stop.IsCancellationRequested)
                {
                    using var context = SmeContext.Create();
                }
            },
            CancellationToken.None,
            TaskCreationOptions.LongRunning,
            TaskScheduler.Default)).ToArray();

        var received = 0;
        for (var i = 0; i < 200; i++)
        {
            SmeLog.SetHandler((_, _) => Interlocked.Increment(ref received), SmeLogLevel.Debug);
            SmeLog.SetHandler(null);
        }

        await stop.CancelAsync();
        var act = async () => await Task.WhenAll(workers);

        await act.Should().NotThrowAsync();
        received.Should().BeGreaterThanOrEqualTo(0);
    }

    [Fact]
    public void SetHandler_LevelCheckedBeforeInstalling_DoesNotLeaveAHalfInstalledHandler()
    {
        var received = new ConcurrentQueue<string>();
        SmeLog.SetHandler((_, message) => received.Enqueue(message), SmeLogLevel.Debug);

        var act = () => SmeLog.SetHandler((_, _) => { }, (SmeLogLevel)99);
        act.Should().Throw<ArgumentOutOfRangeException>();
        using var context = SmeContext.Create();

        received.Should().Contain($"context {context.Id} created", "the previous handler stays in place after a refused call");
    }
}
