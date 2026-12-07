// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

namespace StratosMedia.Engine.Probing;

/// <summary>A file the engine could not probe: a normal outcome for a bad or unsupported file, not an exception.</summary>
/// <param name="Kind">Malformed or unsupported.</param>
/// <param name="Offset">The byte offset of the problem for a malformed file; <see langword="null"/> otherwise.</param>
/// <param name="Reason">A short fixed text from the engine (never file content).</param>
public sealed record ProbeProblem(ProbeProblemKind Kind, long? Offset, string Reason);
