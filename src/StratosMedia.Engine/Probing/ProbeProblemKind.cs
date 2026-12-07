// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

namespace StratosMedia.Engine.Probing;

/// <summary>Why a probe found no media information.</summary>
public enum ProbeProblemKind
{
    /// <summary>The file breaks its format's rules or one of the engine's limits.</summary>
    Malformed,

    /// <summary>The file may be fine, but the engine cannot probe it yet (a container not implemented).</summary>
    Unsupported,
}
