"""Compact measurements. Raw traces and media stay with the private report."""
from agent import read


def select(record, *keys):
    return {k:record[k] for k in keys}


def summarize(root,progress):
    edit,pulse,events,capture,score,game = [
        read(root/n/"report.json") for n in ("edit","pulse","events","audition","score","game")]
    pin = progress["inputs"]
    captures = capture["live"]["captures"]
    source = capture["recording"]["captures"]["source"]
    assert capture["sourceUnchanged"] and source["wav"] == capture["edit"]["source"]
    assert capture["comparison"]["unchangedHead"] and capture["comparison"]["readOnlyDenied"]
    assert capture["film"]["sha256"] == capture["sustain"]["nativePCM"]
    assert capture["removed"]["sameAudio"] and not capture["removed"]["pluginInstalled"]
    assert game["injectedEvents"] == 0 and all(not t["dropped"] for t in game["taps"])
    assert events["browser"]["promoted"] == 1 and events["pressure"]["dropped"] == 2
    assert score["portable"]["browser"]["film"]["starts"] == 3
    assert score["portable"]["browser"]["film"]["edits"] == 17 and score["samplePlanExact"]

    def brief(row):
        return dict(**select(row,"wav","range","ticks","frames","buses","dominantHz","clock","leadSamples"),
                    levels=select(row["levels"],"peakDbfs","loudnessLkfs","loudnessWindow",
                                  "atOrAboveFullScale","rmsDbfs","frames"))
    return dict(
        schema="audio-g18-1",result="pass",package=progress["package"],version=pin["version"],
        host=pin["engine"],player=pin["player"],sdk=pin.get("sdk"),manifest=pin.get("manifest"),
        source="Recorded live from an original Audio instrument in a muted browser game",
        physicalOutput="unmeasured",rate=48000,stages={
            k:select(v,"seconds","temporaryBytes") for k,v in progress["steps"].items()},
        events=select(events,"build","digest","seed","restoredTick","sounds","choices",
                      "alternate","pressure","replay","browser"),
        edit=select(edit,"operators","loop","stream","chain","independence"),
        pulses=select(pulse,"starts","stops","drops","arrivals","sourceRate","wav"),
        input=dict(**select(capture["recording"],"revision","build","sampleRate","interrupted"),
                   capture=brief(source)),
        bake=capture["edit"],live=dict(
            **select(capture["live"],"revision","build","sampleRate","interrupted"),
            captures={k:brief(v) for k,v in captures.items()}),
        comparison=select(capture["comparison"],"source","loop","readOnlyDenied",
            "badChecksumDenied","unchangedHead","restoreMaxError","restoreExact",
            "listener","previewRevision","timelineRevision","delta"),
        continuity=capture["sustain"],film=capture["film"],
        preserved=capture["sourceUnchanged"],removed=capture["removed"],
        score=dict(**select(score,"firstAudibleFrame","rms","starts","edits","drops","timing",
                            "restored","recipe","samplePlanExact","control","musicPCM","samples"),
            replay=select(score["portable"],"build","digest","seek","restored"),
            film=score["portable"]["browser"]["film"],
            timingMs=score["portable"]["browser"]["timing"],
            lookahead=score["portable"]["browser"]["lookahead"],
            worklet=select(score["portable"]["browser"]["worklet"],"rate","late","peakVoices",
                           "underruns")),
        game=dict(**select(game,"build","revision","injectedEvents","metrics"),
            clock=select(game["clock"],"requestedSpacing","observedSpacing","observedBeatDelta",
                         "rebases","mixLate","workletLate","listenerLeadSamples","timing"),
            taps=[select(row,"name","buses","frames","dropped","details") for row in game["taps"]]))

