// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using StratosMedia.Engine.Interop;

namespace StratosMedia.Engine.Tests;

/// <summary>The handle pattern of ABI-01 through the connector: create, use, free, and misuse.</summary>
public sealed class SmeContextTests
{
    [Fact]
    public void Create_TwoContexts_HaveDistinctIds()
    {
        using var first = SmeContext.Create();
        using var second = SmeContext.Create();

        first.Id.Should().NotBe(second.Id);
    }

    [Fact]
    public void Dispose_Twice_DoesNothing()
    {
        var context = SmeContext.Create();

        context.Dispose();
        var again = () => context.Dispose();

        again.Should().NotThrow();
    }

    [Fact]
    public void ContextFree_RawHandleFreedTwice_ReturnsInvalidHandleWithText()
    {
        NativeMethods.SmeContextCreate(out var handle).Should().Be((int)SmeStatus.Ok);
        var raw = handle.DangerousGetHandle();
        handle.Dispose();

        var status = NativeMethods.SmeContextFree(raw);

        status.Should().Be((int)SmeStatus.InvalidHandle);
        NativeError.LastErrorText().Should().Contain("not a live context");
    }

    [Fact]
    public void ContextId_DisposedHandle_ThrowsObjectDisposed()
    {
        NativeMethods.SmeContextCreate(out var handle).Should().Be((int)SmeStatus.Ok);
        handle.Dispose();

        var act = () => NativeMethods.SmeContextId(handle, out _);

        act.Should().Throw<ObjectDisposedException>();
    }

    [Fact]
    public void ThrowIfFailed_InvalidHandle_CarriesStatusAndNativeText()
    {
        NativeMethods.SmeContextCreate(out var handle).Should().Be((int)SmeStatus.Ok);
        var raw = handle.DangerousGetHandle();
        handle.Dispose();

        var act = () => NativeError.ThrowIfFailed(NativeMethods.SmeContextFree(raw), "sme_context_free");

        act.Should().Throw<SmeException>()
            .Where(e => e.Status == SmeStatus.InvalidHandle && e.Message.Contains("not a live context"));
    }
}
