// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Globalization;
using System.Runtime.InteropServices;
using System.Text.RegularExpressions;
using StratosMedia.Engine.Interop;
using StratosMedia.Engine.Tests.TestData;

namespace StratosMedia.Engine.Tests.Interop;

/// <summary>The managed declarations agree with <c>sme.h</c> (ABI-01, ABI-02): constants, enums and the struct layout.</summary>
public sealed partial class AbiContractTests
{
    private static readonly Lazy<IReadOnlyDictionary<string, string>> Defines = new(ReadDefines);

    [Fact]
    public void SmeStatus_EveryHeaderErrorCode_HasTheSameNumber()
    {
        var expected = new Dictionary<string, SmeStatus>
        {
            ["SME_OK"] = SmeStatus.Ok,
            ["SME_ERR_INVALID_ARGUMENT"] = SmeStatus.InvalidArgument,
            ["SME_ERR_BUFFER_TOO_SMALL"] = SmeStatus.BufferTooSmall,
            ["SME_ERR_INTERNAL"] = SmeStatus.Internal,
            ["SME_ERR_INVALID_HANDLE"] = SmeStatus.InvalidHandle,
            ["SME_ERR_IO"] = SmeStatus.Io,
            ["SME_ERR_CANCELLED"] = SmeStatus.Cancelled,
            ["SME_ERR_MALFORMED"] = SmeStatus.Malformed,
            ["SME_ERR_UNSUPPORTED"] = SmeStatus.Unsupported,
        };

        foreach (var (name, status) in expected)
        {
            Defines.Value.Should().ContainKey(name);
            ((int)status).Should().Be(int.Parse(Defines.Value[name], CultureInfo.InvariantCulture), name);
        }

        Defines.Value.Keys.Count(k => k == "SME_OK" || k.StartsWith("SME_ERR_", StringComparison.Ordinal))
            .Should().Be(expected.Count, "every status code of the header has a managed counterpart");
    }

    [Fact]
    public void SmeLogLevel_EveryHeaderLevel_HasTheSameNumber()
    {
        var expected = new Dictionary<string, SmeLogLevel>
        {
            ["SME_LOG_ERROR"] = SmeLogLevel.Error,
            ["SME_LOG_WARNING"] = SmeLogLevel.Warning,
            ["SME_LOG_INFO"] = SmeLogLevel.Info,
            ["SME_LOG_DEBUG"] = SmeLogLevel.Debug,
            ["SME_LOG_TRACE"] = SmeLogLevel.Trace,
        };

        foreach (var (name, level) in expected)
        {
            ((int)level).Should().Be(int.Parse(Defines.Value[name], CultureInfo.InvariantCulture), name);
        }

        Enum.GetValues<SmeLogLevel>().Length.Should().Be(expected.Count);
    }

    [Fact]
    public void AbiVersion_ManagedHeaderAndLoadedLibrary_AreTheSame()
    {
        var header = uint.Parse(Defines.Value["SME_ABI_VERSION"], CultureInfo.InvariantCulture);

        NativeMethods.AbiVersion.Should().Be(header);
        NativeMethods.SmeAbiVersion().Should().Be(header);
    }

    [Fact]
    public void SmeFormatInfo_Layout_IsTheHeaderStruct()
    {
        Marshal.SizeOf<SmeFormatInfo>().Should().Be(56);
        Marshal.OffsetOf<SmeFormatInfo>(nameof(SmeFormatInfo.Container)).Should().Be(0);
        Marshal.OffsetOf<SmeFormatInfo>(nameof(SmeFormatInfo.StreamCount)).Should().Be(4);
        Marshal.OffsetOf<SmeFormatInfo>(nameof(SmeFormatInfo.Flags)).Should().Be(8);
        Marshal.OffsetOf<SmeFormatInfo>(nameof(SmeFormatInfo.Reserved)).Should().Be(12);
        Marshal.OffsetOf<SmeFormatInfo>(nameof(SmeFormatInfo.DurationTicks)).Should().Be(16);
        Marshal.OffsetOf<SmeFormatInfo>(nameof(SmeFormatInfo.BitRate)).Should().Be(48);
    }

    [Fact]
    public void ProbeOpenMemory_Result_HasReservedZeroAndTheContainerOfTheHeader()
    {
        var matroska = Fixtures.Read("h264_aac.mkv");

        NativeMethods.SmeProbeOpenMemory(matroska, (nuint)matroska.Length, out var probe, out _).Should().Be((int)SmeStatus.Ok);
        using (probe)
        {
            NativeMethods.SmeProbeFormat(probe, out var info).Should().Be((int)SmeStatus.Ok);

            info.Reserved.Should().Be(0u, "the header says the field is always 0");
            info.Container.Should().Be(uint.Parse(Defines.Value["SME_CONTAINER_MATROSKA"], CultureInfo.InvariantCulture));
        }
    }

    [GeneratedRegex(@"^#define\s+(SME_[A-Z0-9_]+)\s+(\S+)", RegexOptions.Multiline)]
    private static partial Regex DefineLine();

    private static Dictionary<string, string> ReadDefines()
    {
        var directory = new DirectoryInfo(AppContext.BaseDirectory);
        while (directory is not null && !File.Exists(Path.Combine(directory.FullName, "StratosMedia.Engine.slnx")))
        {
            directory = directory.Parent;
        }

        directory.Should().NotBeNull("the test runs below the repository");
        var header = Path.Combine(directory.FullName, "crates", "sme-ffi", "include", "sme.h");
        var text = File.ReadAllText(header);
        return DefineLine().Matches(text).ToDictionary(m => m.Groups[1].Value, m => m.Groups[2].Value);
    }
}
