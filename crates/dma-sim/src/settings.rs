// Implements 5:2:1a, 5:3:1a, 5:3:1b, 5:3:1c
use dma_proto::*;
use std::collections::BTreeMap;

/// Offline manifests; render assets are optional and never fetched by simulation.
pub fn builtin_settings() -> Vec<SettingManifest> {
    [
        ("sunset-rooftop-bistro","Sunset Rooftop Bistro","Warm terracotta tables overlook a golden city skyline.","espresso_bar","Espresso Bar","order_drink","share_toast","drinks_ready","A pair of drinks arrives at the rooftop table.","rooftop_table","Sunset Table",[1.0,0.72,0.42]),
        ("bioluminescent-conservatory","Bioluminescent Conservatory","Luminous orchids and fern-lined paths surround a glowing pond.","glowing_orchid","Glowing Orchid","discover","illuminate_together","orchid_discovered","A rare orchid reveals a trail of luminous petals.","fern_path","Fern Path",[0.3,0.85,0.65]),
        ("midnight-vinyl-jazz-lounge","Midnight Vinyl Jazz Lounge","Velvet booths and amber lamps frame a shelf of jazz records.","vinyl_turntable","Vinyl Turntable","select_record","dance_together","record_selected","A warm vinyl melody fills the intimate lounge.","dance_floor","Dance Floor",[0.85,0.5,0.3]),
        ("starlit-pier-observatory","Starlit Pier & Observatory","A quiet wooden pier opens onto a dome and a sea of stars.","telescope","Telescope","align","reveal_constellation","telescope_aligned","The telescope aligns with a distant constellation.","star_deck","Star Deck",[0.38,0.5,0.95]),
        ("sculpture-garden-courtyard","Sculpture Garden Courtyard","Moonlit sculptures and winding hedges frame an open-air easel.","shared_easel","Shared Easel","choose_palette","paint_together","palette_chosen","A fresh palette waits beside the shared canvas.","sculpture_walk","Sculpture Walk",[0.7,0.75,0.6]),
        ("lantern-tea-house","Lantern Tea House","Paper lanterns glow above a tea ceremony table and koi bridge.","tea_table","Tea Ceremony Table","steep_tea","pour_together","tea_steeped","Fragrant tea steeps beside the lantern-lit table.","koi_pond_bridge","Koi Pond Bridge",[1.0,0.7,0.4]),
    ].into_iter().map(|(slug,name,description,prop,label,first,second,state,event,landmark,landmark_label,key)| {
        let p=|x,z|Vec3::new(x,0.,z);
        let action=|id:&str,label:&str|AffordanceActionDef {action_name:id.into(),label:label.into(),params_schema:serde_json::json!({"type":"object","properties":{"choice":{"type":"string"}},"additionalProperties":false}),cooldown_ms:1500};
        SettingManifest {
            slug:slug.into(),name:name.into(),description:description.into(),
            spawn_point_a:Pose3D{position:p(-0.8,-1.2),..Default::default()},spawn_point_b:Pose3D{position:p(0.8,-1.2),..Default::default()},
            walkable_min:Vec3::new(-8.,0.,-6.),walkable_max:Vec3::new(8.,0.1,6.),nav_polygons:vec![vec![p(-8.,-6.),p(8.,-6.),p(8.,6.),p(-8.,6.)]],
            camera_presets:vec![CameraPreset{id:"arrival".into(),label:"Arrival two-shot".into(),eye:Vec3::new(0.,3.5,-6.),target:Vec3::new(0.,1.,0.),fov_deg:50.},CameraPreset{id:"activity".into(),label:"Shared activity".into(),eye:Vec3::new(4.,3.,4.),target:Vec3::new(0.,1.,1.),fov_deg:45.},CameraPreset{id:"landmark".into(),label:landmark_label.into(),eye:Vec3::new(-5.,2.5,2.),target:Vec3::new(-3.,1.,2.),fov_deg:55.}],
            ambient_audio_url:None,sh_light_probe:ShLightProbe{key_rgb:key,..Default::default()},
            zones:vec![ZoneDef{id:"arrival".into(),label:"Arrival".into(),center:p(0.,-1.2),radius_m:2.,description:"Meet your partner here.".into()},ZoneDef{id:"activity".into(),label:label.into(),center:p(0.,1.),radius_m:2.,description:event.into()},ZoneDef{id:landmark.into(),label:landmark_label.into(),center:p(-3.,2.),radius_m:1.8,description:format!("Explore the {landmark_label} together.")},ZoneDef{id:"quiet_corner".into(),label:"Quiet conversation".into(),center:p(4.,-2.),radius_m:2.,description:"A secluded spot to talk.".into()}],
            affordances:vec![AffordanceDef{id:prop.into(),label:label.into(),anchor_position:p(0.,1.),interaction_radius_m:2.,prop_glb_uri:None,allowed_actions:vec![action(first,"Prepare activity"),action(second,"Share activity")]},AffordanceDef{id:landmark.into(),label:landmark_label.into(),anchor_position:p(-3.,2.),interaction_radius_m:1.8,prop_glb_uri:None,allowed_actions:vec![action("observe","Look closely")]}],
            activity_fsm:ActivityStateMachine {initial_state:"ready".into(),initial_vars:BTreeMap::from([("venue".into(),serde_json::json!(slug)),("completed".into(),serde_json::json!(false))]),transitions:vec![FsmTransitionRule{affordance_id:prop.into(),action_name:first.into(),required_state:Some("ready".into()),next_state:state.into(),event_description:event.into(),requires_both_within_m:None},FsmTransitionRule{affordance_id:prop.into(),action_name:second.into(),required_state:Some(state.into()),next_state:"shared_moment".into(),event_description:format!("Both partners share the {label} activity."),requires_both_within_m:Some(2.)},FsmTransitionRule{affordance_id:landmark.into(),action_name:"observe".into(),required_state:None,next_state:"ready".into(),event_description:format!("A new detail catches your eye at the {landmark_label}."),requires_both_within_m:None}]},
        }
    }).collect()
}
