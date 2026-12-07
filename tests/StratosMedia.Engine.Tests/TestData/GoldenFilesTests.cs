// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

namespace StratosMedia.Engine.Tests.TestData;

/// <summary>Proves the golden-file loader finds <c>corpus/golden/</c> from the repository root.</summary>
public sealed class GoldenFilesTests
{
    private const string NotGenerated = "corpus/golden is not on this machine (python3 -I scripts/corpus/golden.py --write)";

    [Fact]
    public void Root_FromTestBinaryFolder_EndsWithCorpusGolden()
    {
        Assert.SkipWhen(Environment.GetEnvironmentVariable("SME_GOLDEN_DIR") is not null, "SME_GOLDEN_DIR overrides the folder");

        GoldenFiles.Root.Should().EndWith(Path.Combine("corpus", "golden"));
    }

    [Fact]
    public void Exists_GoldenFilesGenerated_FolderIsPresent()
    {
        Assert.SkipUnless(GoldenFiles.Exists, NotGenerated);

        Directory.Exists(GoldenFiles.Root).Should().BeTrue();
    }

    [Fact]
    public void LoadJson_ProbeFile_ParsesObject()
    {
        Assert.SkipUnless(GoldenFiles.Files("probe", "*.json").Count > 0, NotGenerated);
        var first = Path.GetFileName(GoldenFiles.Files("probe", "*.json")[0]);

        using var document = GoldenFiles.LoadJson($"probe/{first}");

        document.RootElement.TryGetProperty("format", out _).Should().BeTrue();
    }
}
