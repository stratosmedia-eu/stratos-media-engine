// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Text;
using StratosMedia.Engine.Probing;
using StratosMedia.Engine.Tests.Streams;
using StratosMedia.Engine.Tests.TestData;

namespace StratosMedia.Engine.Tests.Probing;

/// <summary>
/// The probe through the connector in the shapes the first tests leave out: field values longer than the stack
/// buffer, non-ASCII text, many streams, concurrent probes, short reads, a stream that is disposed under the probe. The files
/// are built bytes or committed fixtures; the connector parses nothing, it only has to carry what the Rust core returns.
/// </summary>
public sealed class ProbeScenarioTests
{
    private static readonly byte[] Mp4 = Fixtures.Read("h264_aac.mp4");

    [Theory]
    [InlineData(0)]
    [InlineData(1)]
    [InlineData(127)]
    [InlineData(128)]
    [InlineData(129)]
    [InlineData(1000)]
    [InlineData(70_000)]
    public void Probe_CodecPrivateOfAnyLength_ArrivesByteForByte(int length)
    {
        var data = new byte[length];
        new Random(length).NextBytes(data);
        var file = MatroskaFile.Build([new MatroskaFile.Track(1, 2, "A_AAC", CodecPrivate: data)]);

        var stream = MediaOf(MediaProbe.Probe(file)).Streams.Single();

        stream.CodecPrivate.ToArray().Should().Equal(data);
    }

    [Theory]
    [InlineData("eng")]
    [InlineData("日本語")]
    [InlineData("Škvorc 🎬")]
    public void Probe_NonAsciiLanguage_RoundTripsAsUtf8(string language)
    {
        var file = MatroskaFile.Build([new MatroskaFile.Track(1, 2, "A_AAC", Language: Encoding.UTF8.GetBytes(language))]);

        MediaOf(MediaProbe.Probe(file)).Streams.Single().Language.Should().Be(language);
    }

    [Fact]
    public void Probe_LanguageLongerThanTheStackBuffer_TakesTheSecondCallAndKeepsAllText()
    {
        var language = string.Concat(Enumerable.Repeat("語", 200));
        var file = MatroskaFile.Build([new MatroskaFile.Track(1, 2, "A_AAC", Language: Encoding.UTF8.GetBytes(language))]);

        MediaOf(MediaProbe.Probe(file)).Streams.Single().Language.Should().Be(language);
    }

    [Fact]
    public void Probe_LanguageThatIsNotUtf8_IsAMalformedProblemNotAnException()
    {
        var file = MatroskaFile.Build([new MatroskaFile.Track(1, 2, "A_AAC", Language: [0xFF, 0xFE, 0xC3, 0x28])]);

        var problem = ProblemOf(MediaProbe.Probe(file));

        problem.Kind.Should().Be(ProbeProblemKind.Malformed);
        problem.Offset.Should().BeGreaterThan(0);
    }

    [Fact]
    public void Probe_ManyStreams_AreAllReadInOrderWithTheirOwnFields()
    {
        var tracks = Enumerable.Range(1, 120)
            .Select(i => new MatroskaFile.Track(i, 2, "A_AAC", Encoding.UTF8.GetBytes($"l{i:000}"), new byte[i]))
            .ToArray();

        var streams = MediaOf(MediaProbe.Probe(MatroskaFile.Build(tracks))).Streams;

        streams.Should().HaveCount(120);
        streams.Select(s => s.Index).Should().Equal(Enumerable.Range(0, 120));
        streams.Select(s => s.Language).Should().Equal(tracks.Select(t => $"l{t.Number:000}"));
        streams.Select(s => s.CodecPrivate.Length).Should().Equal(tracks.Select(t => t.Number));
    }

    [Fact]
    public void Probe_MoreStreamsThanTheLimit_IsAMalformedProblem()
    {
        // 130 tracks need two-byte numbers in no field here: track numbers wrap in the builder, which the probe does not mind.
        var tracks = Enumerable.Range(1, 130).Select(i => new MatroskaFile.Track(i % 200 + 1, 2, "A_AAC"));

        var problem = ProblemOf(MediaProbe.Probe(MatroskaFile.Build(tracks)));

        problem.Kind.Should().Be(ProbeProblemKind.Malformed);
        problem.Reason.Should().Contain("tracks");
    }

    [Fact]
    public void Probe_ManyThreadsAtOnce_EachGetsTheResultItWouldGetAlone()
    {
        var inputs = new[]
        {
            Mp4,
            Fixtures.Read("h264_aac_fmp4.mp4"),
            Fixtures.Read("mkv_multi.mkv"),
            Fixtures.Read("hostile/h264_aac_trunc16.mp4"),
            MatroskaFile.Build([new MatroskaFile.Track(1, 2, "A_AAC", CodecPrivate: new byte[300])]),
        };
        var alone = inputs.Select(i => MediaProbe.Probe(i)).ToArray();

        var together = Enumerable.Range(0, 64)
            .AsParallel()
            .WithDegreeOfParallelism(16)
            .Select(i => (Index: i % inputs.Length, Result: MediaProbe.Probe(inputs[i % inputs.Length])))
            .ToArray();

        foreach (var (index, result) in together)
        {
            Describe(result).Should().Be(Describe(alone[index]));
        }
    }

    [Fact]
    public async Task ProbeAsync_ManyStreamsAtOnce_EachEqualsTheMemoryProbe()
    {
        var expected = Describe(MediaProbe.Probe(Mp4));
        var tasks = Enumerable.Range(0, 24).Select(async _ =>
        {
            using var stream = new TestStream(Mp4);
            return Describe(await MediaProbe.ProbeAsync(stream, TestContext.Current.CancellationToken));
        });

        var results = await Task.WhenAll(tasks);

        results.Should().OnlyContain(r => r == expected);
    }

    [Theory]
    [InlineData("h264_aac.mp4")]
    [InlineData("h264_aac_fmp4.mp4")]
    [InlineData("mkv_multi.mkv")]
    public async Task ProbeAsync_StreamThatReturnsOneByteAtATime_EqualsTheMemoryProbe(string name)
    {
        var data = Fixtures.Read(name);
        using var stream = new TestStream(data) { MaxRead = 1 };

        var result = await MediaProbe.ProbeAsync(stream, TestContext.Current.CancellationToken);

        Describe(result).Should().Be(Describe(MediaProbe.Probe(data)));
        stream.Reads.Should().BeGreaterThan(100, "the probe really pulled the bytes in small pieces");
    }

    [Fact]
    public async Task ProbeAsync_StreamEndingInsideTheMetadataEarlierThanItsLength_IsAMalformedProblem()
    {
        using var stream = new ShortStream(Mp4, 200);

        var result = await MediaProbe.ProbeAsync(stream, TestContext.Current.CancellationToken);

        ProblemOf(result).Kind.Should().Be(ProbeProblemKind.Malformed);
    }

    [Fact]
    public async Task ProbeAsync_StreamDisposedWhileProbing_ThrowsItsExceptionAndTheNextProbeWorks()
    {
        TestStream? stream = null;
        stream = new TestStream(Mp4) { OnRead = () => stream?.Dispose() };

        var act = () => MediaProbe.ProbeAsync(stream, TestContext.Current.CancellationToken);

        await act.Should().ThrowAsync<ObjectDisposedException>();
        using var next = new TestStream(Mp4);
        MediaOf(await MediaProbe.ProbeAsync(next, TestContext.Current.CancellationToken)).Streams.Should().HaveCount(2);
    }

    [Fact]
    public async Task ProbeAsync_ManyCancelledAndSuccessfulProbesTogether_DoNotDisturbEachOther()
    {
        var tasks = Enumerable.Range(0, 40).Select(async i =>
        {
            using var cts = new CancellationTokenSource();
            using var stream = new TestStream(Mp4);
            if (i % 2 == 0)
            {
                await cts.CancelAsync();
            }

            try
            {
                return Describe(await MediaProbe.ProbeAsync(stream, cts.Token));
            }
            catch (OperationCanceledException)
            {
                return "cancelled";
            }
        });

        var results = await Task.WhenAll(tasks);

        results.Count(r => r == "cancelled").Should().Be(20);
        results.Where(r => r != "cancelled").Distinct().Should().ContainSingle();
    }

    /// <summary>A string that is equal for equal results (records with memory fields do not compare by value).</summary>
    private static string Describe(ProbeResult result) =>
        result.IsSuccess
            ? string.Join(
                "|",
                result.Media.Container,
                result.Media.FormatName,
                result.Media.DurationMs,
                result.Media.BitRate,
                string.Join(
                    ";",
                    result.Media.Streams.Select(s => $"{s.Index},{s.Kind},{s.CodecName},{s.Profile},{s.Width},{s.Height},{s.PixelFormat},{s.SampleRate},{s.Channels},{s.ChannelLayout},{s.TimeBase},{s.DurationMs},{s.Language},{s.IsDefault},{s.IsForced},{Convert.ToHexString(s.CodecPrivate.Span)}")))
            : $"{result.Problem.Kind}@{result.Problem.Offset}:{result.Problem.Reason}";

    private static MediaInfo MediaOf(ProbeResult result) =>
        result.IsSuccess ? result.Media : throw new Xunit.Sdk.XunitException($"expected media, got {result.Problem}");

    private static ProbeProblem ProblemOf(ProbeResult result) =>
        result.IsSuccess ? throw new Xunit.Sdk.XunitException("expected a problem, got media") : result.Problem;

    /// <summary>A seekable stream that says it is longer than the bytes it has.</summary>
    private sealed class ShortStream(byte[] data, int available) : MemoryStream(data, 0, available, writable: false)
    {
        private readonly long _claimed = data.Length;

        public override long Length => _claimed;
    }
}
