use crate::edit::{FPS, Plan};
use serde_json::{Value, json};

pub(crate) fn range(frames: u32) -> Value {
    json!({"OTIO_SCHEMA":"TimeRange.1",
        "start_time":{"OTIO_SCHEMA":"RationalTime.1","value":0.0,"rate":FPS as f64},
        "duration":{"OTIO_SCHEMA":"RationalTime.1","value":frames as f64,"rate":FPS as f64}})
}

pub(crate) fn clip(file: &str, frames: u32, metadata: Value) -> Value {
    json!({"OTIO_SCHEMA":"Clip.2","name":file,"source_range":range(frames),
      "metadata":metadata,"effects":[],"markers":[],"enabled":true,
      "active_media_reference_key":"DEFAULT_MEDIA","media_references":{"DEFAULT_MEDIA":{
        "OTIO_SCHEMA":"ExternalReference.1","name":file,"target_url":file,
        "available_range":range(frames),"metadata":{}}}})
}

pub(crate) fn track(kind: &str, clips: Vec<Value>) -> Value {
    json!({"OTIO_SCHEMA":"Track.1","name":kind,"kind":kind,"children":clips,
        "metadata":{},"effects":[],"markers":[],"enabled":true,"source_range":null})
}

pub fn timeline(plan: &Plan, orientation: &str, total: u32) -> Value {
    let video = plan
        .shots
        .iter()
        .enumerate()
        .map(|(i, s)| {
            clip(
                &format!("{orientation}/{i:03}.mp4"),
                s.play_frames(),
                json!({"cinebase":s}),
            )
        })
        .collect();
    let audio = vec![clip("mix.wav", total, json!({}))];
    json!({"OTIO_SCHEMA":"Timeline.1","name":format!("{} · {orientation}",plan.name),
      "metadata":{"cinebase_version":plan.version},"global_start_time":null,
      "tracks":{"OTIO_SCHEMA":"Stack.1","name":"tracks","metadata":{},"effects":[],"markers":[],
      "source_range":null,"children":[track("Video",video),track("Audio",audio)]}})
}
