// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Diagnostics.CodeAnalysis;

namespace StratosMedia.Engine.Probing;

/// <summary>
/// The outcome of a probe: either <see cref="Media"/> or a <see cref="Problem"/> (a malformed or unsupported file is a
/// normal outcome, never an exception; security.md).
/// </summary>
public sealed record ProbeResult
{
    private ProbeResult(MediaInfo? media, ProbeProblem? problem)
    {
        Media = media;
        Problem = problem;
    }

    /// <summary>What was found; <see langword="null"/> when <see cref="Problem"/> is set.</summary>
    public MediaInfo? Media { get; }

    /// <summary>Why nothing was found; <see langword="null"/> when <see cref="Media"/> is set.</summary>
    public ProbeProblem? Problem { get; }

    /// <summary>Whether the probe found media information.</summary>
    [MemberNotNullWhen(true, nameof(Media))]
    [MemberNotNullWhen(false, nameof(Problem))]
    public bool IsSuccess => Media is not null;

    /// <summary>A successful outcome.</summary>
    /// <param name="media">What was found.</param>
    /// <returns>The outcome.</returns>
    public static ProbeResult Success(MediaInfo media)
    {
        ArgumentNullException.ThrowIfNull(media);
        return new ProbeResult(media, null);
    }

    /// <summary>An outcome without media information.</summary>
    /// <param name="problem">Why.</param>
    /// <returns>The outcome.</returns>
    public static ProbeResult Failure(ProbeProblem problem)
    {
        ArgumentNullException.ThrowIfNull(problem);
        return new ProbeResult(null, problem);
    }
}
