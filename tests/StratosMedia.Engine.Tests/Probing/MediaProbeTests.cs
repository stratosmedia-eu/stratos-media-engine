// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using StratosMedia.Engine.Probing;
using StratosMedia.Engine.Tests.Streams;
using StratosMedia.Engine.Tests.TestData;

namespace StratosMedia.Engine.Tests.Probing;

/// <summary>
/// The probe through the connector: each call reaches the Rust core and its result becomes records. The
/// expected values are those of the reference ffprobe's subset for the fixture
/// (<c>corpus/golden/fixtures-probe/h264_aac.mp4.probe.json</c>); the connector parses nothing itself.
/// </summary>
public sealed class MediaProbeTests
{
    [Fact]
    public void Probe_Mp4FixtureInMemory_ReturnsFormatLikeFfprobe()
    {
        var media = MediaOf(MediaProbe.Probe(Fixtures.Read("h264_aac.mp4")));

        media.Container.Should().Be(ContainerFormat.Mp4);
        media.FormatName.Should().Be("mov,mp4,m4a,3gp,3g2,mj2");
        media.DurationMs.Should().Be(200);
        media.BitRate.Should().Be(157160);
        media.Streams.Should().HaveCount(2);
    }

    [Fact]
    public void Probe_Mp4FixtureInMemory_ReturnsStreamsLikeFfprobe()
    {
        var streams = MediaOf(MediaProbe.Probe(Fixtures.Read("h264_aac.mp4"))).Streams;

        var video = streams[0];
        video.Kind.Should().Be(MediaStreamKind.Video);
        video.CodecName.Should().Be("h264");
        (video.Width, video.Height).Should().Be((64, 36));
        video.TimeBase.ToString().Should().Be("1/10240");
        video.DurationMs.Should().Be(200);
        video.Language.Should().Be("und");
        video.IsDefault.Should().BeTrue();
        video.IsForced.Should().BeFalse();
        video.SampleRate.Should().BeNull();

        var audio = streams[1];
        audio.Kind.Should().Be(MediaStreamKind.Audio);
        audio.CodecName.Should().Be("aac");
        (audio.SampleRate, audio.Channels, audio.ChannelLayout).Should().Be((8000, 1, "mono"));
        audio.TimeBase.Should().Be(new Rational(1, 8000));
        audio.Width.Should().BeNull();
    }

    [Fact]
    public void Probe_MultiTrackMatroska_ReturnsLanguagesAndForcedFlagLikeFfprobe()
    {
        // corpus/golden/fixtures-ffprobe/mkv_multi.mkv.json: no language tag on the video, eng and fra audio, a forced
        // subtitle track, then the attachment stream.
        var streams = MediaOf(MediaProbe.Probe(Fixtures.Read("mkv_multi.mkv"))).Streams;

        streams.Select(s => s.Language).Should().Equal(null, "eng", "fra", null, null);
        streams[3].Kind.Should().Be(MediaStreamKind.Subtitle);
        streams[3].IsForced.Should().BeTrue();
        streams.Should().OnlyContain(s => !s.IsHearingImpaired && !s.IsDub && !s.IsAttachedPicture);
    }

    [Fact]
    public async Task ProbeAsync_Mp4FixtureAsStream_EqualsTheMemoryProbe()
    {
        var data = Fixtures.Read("h264_aac_fmp4.mp4");
        using var stream = new TestStream(data) { Position = 9 };

        var fromStream = MediaOf(await MediaProbe.ProbeAsync(stream, TestContext.Current.CancellationToken));
        var fromMemory = MediaOf(MediaProbe.Probe(data));

        // CodecPrivate is ReadOnlyMemory<byte>: the equivalency check compares it by reference, so compare the bytes apart.
        fromStream.Streams.Should().BeEquivalentTo(fromMemory.Streams, o => o.Excluding(x => x.CodecPrivate));
        fromStream.Streams.Select(x => x.CodecPrivate.ToArray())
            .Should().BeEquivalentTo(fromMemory.Streams.Select(x => x.CodecPrivate.ToArray()), o => o.WithStrictOrdering());
        fromStream.DurationMs.Should().Be(fromMemory.DurationMs);
    }

    [Fact]
    public void Probe_TruncatedFile_IsMalformedResultWithOffset()
    {
        var data = Fixtures.Read("hostile/h264_aac_trunc16.mp4");

        var problem = ProblemOf(MediaProbe.Probe(data));

        problem.Kind.Should().Be(ProbeProblemKind.Malformed);
        problem.Offset.Should().BeInRange(0, data.Length);
        problem.Reason.Should().Contain("malformed at offset");
    }

    [Fact]
    public void Probe_EmptyInput_IsMalformedAtZero()
    {
        var problem = ProblemOf(MediaProbe.Probe([]));

        problem.Kind.Should().Be(ProbeProblemKind.Malformed);
        problem.Offset.Should().Be(0);
    }

    [Fact]
    public async Task ProbeAsync_MpegTsFixture_IsUnsupportedResult()
    {
        using var stream = new TestStream(Fixtures.Read("h264_aac.ts"));

        var problem = ProblemOf(await MediaProbe.ProbeAsync(stream, TestContext.Current.CancellationToken));

        problem.Kind.Should().Be(ProbeProblemKind.Unsupported);
        problem.Offset.Should().BeNull();
    }

    [Fact]
    public async Task ProbeAsync_NonSeekableStream_ThrowsArgumentException()
    {
        using var stream = new TestStream(Fixtures.Read("h264_aac.mp4"), canSeek: false);

        var act = () => MediaProbe.ProbeAsync(stream, TestContext.Current.CancellationToken);

        await act.Should().ThrowAsync<ArgumentException>().WithParameterName("stream");
    }

    [Fact]
    public async Task ProbeAsync_AlreadyCancelledToken_ThrowsOperationCanceled()
    {
        using var stream = new TestStream(Fixtures.Read("h264_aac.mp4"));

        var act = () => MediaProbe.ProbeAsync(stream, new CancellationToken(canceled: true));

        await act.Should().ThrowAsync<OperationCanceledException>();
        stream.Reads.Should().Be(0);
    }

    [Fact]
    public void Probe_EveryHostileFixture_ReturnsAResultWithoutThrowing()
    {
        foreach (var name in new[] { "h264_aac_trunc16.mp4", "h264_aac_moov_len_huge.mp4", "h264_aac_moov_twice.mp4", "h264_aac_fmp4_no_ftyp.mp4", "h264_aac_ebml_len_zero.mkv", "vp9_opus_flips20.webm", "h264_aac_trunc_half.ts" })
        {
            var result = MediaProbe.Probe(Fixtures.Read($"hostile/{name}"));

            (result.Media is not null ^ result.Problem is not null).Should().BeTrue(name);
        }
    }

    private static MediaInfo MediaOf(ProbeResult result) =>
        result.IsSuccess ? result.Media : throw new Xunit.Sdk.XunitException($"expected media, got {result.Problem}");

    private static ProbeProblem ProblemOf(ProbeResult result) =>
        result.IsSuccess ? throw new Xunit.Sdk.XunitException("expected a problem, got media") : result.Problem;
}
