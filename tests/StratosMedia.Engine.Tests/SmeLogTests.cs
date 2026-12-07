// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Collections.Concurrent;

namespace StratosMedia.Engine.Tests;

/// <summary>
/// The log callback of ABI-01 through the connector. The callback is process-wide: the tests of this class run one
/// after the other (one class), other classes may log into it meanwhile, so assertions look for this class's own
/// context ids.
/// </summary>
[Collection("SmeLog")]
public sealed class SmeLogTests : IDisposable
{
    public void Dispose() => SmeLog.SetHandler(null);

    [Fact]
    public void SetHandler_DebugLevel_ReceivesContextLifetime()
    {
        var received = new ConcurrentQueue<(SmeLogLevel Level, string Message)>();
        SmeLog.SetHandler((level, message) => received.Enqueue((level, message)), SmeLogLevel.Debug);

        ulong id;
        using (var context = SmeContext.Create())
        {
            id = context.Id;
        }

        received.Should().Contain((SmeLogLevel.Debug, $"context {id} created"));
        received.Should().Contain((SmeLogLevel.Debug, $"context {id} freed"));
    }

    [Fact]
    public void SetHandler_ErrorLevel_FiltersDebugMessages()
    {
        var received = new ConcurrentQueue<string>();
        SmeLog.SetHandler((_, message) => received.Enqueue(message), SmeLogLevel.Error);

        using var context = SmeContext.Create();

        received.Should().NotContain($"context {context.Id} created");
    }

    [Fact]
    public void SetHandler_HandlerThrows_ExceptionStaysInManagedCode()
    {
        SmeLog.SetHandler((_, _) => throw new InvalidOperationException("handler failed"), SmeLogLevel.Debug);

        var act = () => SmeContext.Create().Dispose();

        act.Should().NotThrow();
        SmeLog.LastHandlerException.Should().BeOfType<InvalidOperationException>();
    }

    [Fact]
    public void SetHandler_Null_StopsDelivery()
    {
        var received = new ConcurrentQueue<string>();
        SmeLog.SetHandler((_, message) => received.Enqueue(message), SmeLogLevel.Debug);
        SmeLog.SetHandler(null);

        using var context = SmeContext.Create();

        received.Should().NotContain($"context {context.Id} created");
    }

    [Fact]
    public void SetHandler_UndefinedLevel_Throws()
    {
        var act = () => SmeLog.SetHandler((_, _) => { }, (SmeLogLevel)9);

        act.Should().Throw<ArgumentOutOfRangeException>();
    }
}
