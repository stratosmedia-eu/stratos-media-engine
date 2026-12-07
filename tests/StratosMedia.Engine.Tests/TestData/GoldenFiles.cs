// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Text.Json;

namespace StratosMedia.Engine.Tests.TestData;

/// <summary>
/// Finds the golden outputs of the reference build (<c>corpus/golden/</c>, made by <c>scripts/corpus/golden.py</c>)
/// from the repository root and loads them for comparison tests. <c>SME_GOLDEN_DIR</c> overrides the folder.
/// </summary>
internal static class GoldenFiles
{
    private const string SolutionFile = "StratosMedia.Engine.slnx";
    private const string OverrideVariable = "SME_GOLDEN_DIR";

    /// <summary>Gets the golden folder; it need not exist (see <see cref="Exists"/>).</summary>
    public static string Root { get; } = Locate();

    /// <summary>Gets a value indicating whether the golden folder is present on this machine.</summary>
    public static bool Exists => Directory.Exists(Root);

    /// <summary>Gets the full path of a file below the golden folder.</summary>
    /// <param name="relativePath">Path below <c>corpus/golden/</c>, with <c>/</c> separators (<c>probe/h264_aac_mp4.json</c>).</param>
    /// <returns>The full path; the file need not exist.</returns>
    public static string PathOf(string relativePath) =>
        Path.Combine(Root, relativePath.Replace('/', Path.DirectorySeparatorChar));

    /// <summary>Lists the files of a golden sub-folder.</summary>
    /// <param name="folder">Sub-folder below <c>corpus/golden/</c>, for example <c>probe</c>.</param>
    /// <param name="searchPattern">File name pattern, for example <c>*.json</c>.</param>
    /// <returns>Full paths in name order; empty when the folder is absent.</returns>
    public static IReadOnlyList<string> Files(string folder, string searchPattern = "*")
    {
        var path = PathOf(folder);
        if (!Directory.Exists(path))
        {
            return [];
        }

        var files = Directory.GetFiles(path, searchPattern);
        Array.Sort(files, StringComparer.Ordinal);
        return files;
    }

    /// <summary>Loads a golden JSON file. The caller disposes the document.</summary>
    /// <param name="relativePath">Path below <c>corpus/golden/</c>.</param>
    /// <returns>The parsed document.</returns>
    /// <exception cref="FileNotFoundException">The file does not exist (golden files not generated).</exception>
    public static JsonDocument LoadJson(string relativePath)
    {
        var path = PathOf(relativePath);
        using var stream = File.OpenRead(path);
        return JsonDocument.Parse(stream);
    }

    private static string Locate()
    {
        var overridden = Environment.GetEnvironmentVariable(OverrideVariable);
        if (!string.IsNullOrEmpty(overridden))
        {
            return Path.GetFullPath(overridden);
        }

        for (var directory = new DirectoryInfo(AppContext.BaseDirectory); directory is not null; directory = directory.Parent)
        {
            if (File.Exists(Path.Combine(directory.FullName, SolutionFile)))
            {
                return Path.Combine(directory.FullName, "corpus", "golden");
            }
        }

        throw new InvalidOperationException($"Repository root ({SolutionFile}) not found above {AppContext.BaseDirectory}.");
    }
}
