// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Text;
using StratosMedia.Engine.Interop;

namespace StratosMedia.Engine.Tests.Interop;

/// <summary>Error details through the connector (ABI-01): status codes, the per-thread last error and forged handles.</summary>
public sealed class ErrorDetailsTests
{
    /// <summary>Makes the calling thread's last error non-empty: frees a handle that was never live.</summary>
    private static void ForceError() =>
        NativeMethods.SmeContextFree(new IntPtr(0x1234_5678)).Should().Be((int)SmeStatus.InvalidHandle);

    [Fact]
    public void Hello_BufferTooSmall_ReportsTheRequiredLengthAndWritesNothing()
    {
        var output = new byte[4];
        ReadOnlySpan<byte> name = "Stratos"u8;

        var status = NativeMethods.SmeHello(name, (nuint)name.Length, output, (nuint)output.Length, out var required);

        status.Should().Be((int)SmeStatus.BufferTooSmall);
        required.Should().BeGreaterThan((nuint)output.Length);
        output.Should().OnlyContain(b => b == 0, "nothing is written when the buffer is short");
    }

    [Fact]
    public void Hello_ExactCapacity_FillsTheBufferWithoutTerminator()
    {
        ReadOnlySpan<byte> name = "x"u8;
        NativeMethods.SmeHello(name, 1, new byte[1], 1, out var required);
        var output = new byte[(int)required];

        var status = NativeMethods.SmeHello(name, 1, output, required, out var written);

        status.Should().Be((int)SmeStatus.Ok);
        written.Should().Be(required);
        Encoding.UTF8.GetString(output).Should().StartWith("Hello, x, from ").And.NotContain("\0");
    }

    [Fact]
    public void LastError_ForgedContextHandle_IsInvalidHandleWithTextOfAtMost512Bytes()
    {
        var forged = new IntPtr(0x1234_5678);

        var status = NativeMethods.SmeContextFree(forged);

        status.Should().Be((int)SmeStatus.InvalidHandle, "a forged handle never reaches undefined behaviour");
        var text = NativeError.LastErrorText();
        text.Should().NotBeEmpty();
        Encoding.UTF8.GetByteCount(text).Should().BeLessThanOrEqualTo(512);
    }

    [Fact]
    public void LastError_ForgedStreamHandle_IsInvalidHandle()
    {
        NativeMethods.SmeStreamFree(new IntPtr(0x7777_0000)).Should().Be((int)SmeStatus.InvalidHandle);
        NativeError.LastErrorText().Should().NotBeEmpty();
    }

    [Fact]
    public void Free_NullHandles_AreNoOps()
    {
        NativeMethods.SmeContextFree(IntPtr.Zero).Should().Be((int)SmeStatus.Ok);
        NativeMethods.SmeStreamFree(IntPtr.Zero).Should().Be((int)SmeStatus.Ok);
        NativeError.LastErrorText().Should().BeEmpty();
    }

    [Fact]
    public void LastError_NextSuccessfulCall_ClearsTheText()
    {
        ForceError();
        NativeError.LastErrorText().Should().NotBeEmpty();

        using var context = SmeContext.Create();

        NativeError.LastErrorText().Should().BeEmpty("every function except sme_last_error clears the last error first");
    }

    [Fact]
    public void LastError_ReadingItTwice_DoesNotChangeIt()
    {
        ForceError();

        var first = NativeError.LastErrorText();
        var second = NativeError.LastErrorText();

        second.Should().Be(first);
    }

    [Fact]
    public void LastError_IsPerThread_AndAnotherThreadSeesNone()
    {
        ForceError();
        var mine = NativeError.LastErrorText();

        // A plain thread and Join, not await: after an await the test could go on on another pool thread, whose text
        // is empty, and fail under load.
        var other = "unset";
        var thread = new Thread(() => other = NativeError.LastErrorText());
        thread.Start();
        thread.Join();

        other.Should().BeEmpty("the text belongs to the thread whose call failed");
        NativeError.LastErrorText().Should().Be(mine);
    }

    [Fact]
    public async Task LastError_FailuresOnManyThreads_KeepTheirOwnText()
    {
        var tasks = Enumerable.Range(0, 16).Select(i => Task.Factory.StartNew(
            () =>
            {
                var forged = new IntPtr(0x1000 + i);
                NativeMethods.SmeContextFree(forged).Should().Be((int)SmeStatus.InvalidHandle);
                return NativeError.LastErrorText();
            },
            CancellationToken.None,
            TaskCreationOptions.LongRunning,
            TaskScheduler.Default));

        var texts = await Task.WhenAll(tasks);

        texts.Should().OnlyContain(t => t.Length > 0);
    }

    [Fact]
    public void ThrowIfFailed_UnknownStatus_KeepsTheNumberInTheException()
    {
        var act = () => NativeError.ThrowIfFailed(42, "some_function");

        act.Should().Throw<SmeException>()
            .Where(e => (int)e.Status == 42 && e.Message.Contains("some_function", StringComparison.Ordinal));
    }

    [Fact]
    public void ThrowIfFailed_Ok_DoesNotThrow()
    {
        var act = () => NativeError.ThrowIfFailed((int)SmeStatus.Ok, "sme_context_create");

        act.Should().NotThrow();
    }
}
