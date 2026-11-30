use org_cloud_proto::*;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;

fn canonical<T: DeserializeOwned + Serialize>(input: &[u8]) -> Result<Value, InvalidJson> {
    let decoded = decode_json::<T>(input)?;
    serde_json::to_value(decoded).map_err(|_| InvalidJson)
}

fn validate(schema: &str, input: &[u8]) -> Result<Value, InvalidJson> {
    match schema {
        "ParRequest" => canonical::<ParRequest>(input),
        "ParResponse" => canonical::<ParResponse>(input),
        "AuthorizeQuery" => canonical::<AuthorizeQuery>(input),
        "CallbackQuery" => canonical::<CallbackQuery>(input),
        "TokenRequest" => canonical::<TokenRequest>(input),
        "LinkCompleted" => canonical::<LinkCompleted>(input),
        "RelinkPending" => canonical::<RelinkPending>(input),
        "DeviceStartRequest" => canonical::<DeviceStartRequest>(input),
        "DeviceStartResponse" => canonical::<DeviceStartResponse>(input),
        "DevicePollRequest" => canonical::<DevicePollRequest>(input),
        "HqStatus" => canonical::<HqStatus>(input),
        "RotateRequest" => canonical::<RotateRequest>(input),
        "RotateResponse" => canonical::<RotateResponse>(input),
        "EndpointPath" => canonical::<EndpointPath>(input),
        "RegisterEndpoint" => canonical::<RegisterEndpoint>(input),
        "Error" => canonical::<ErrorEnvelope>(input),
        _ => panic!("missing wire validator for {schema}"),
    }
}

#[test]
fn every_wire_fixture_matches_the_typed_api() {
    let fixtures: Value =
        serde_json::from_str(include_str!("../test-vectors/v1/wire.json")).unwrap();
    for example in fixtures["values"].as_array().unwrap() {
        let schema = example["schema"].as_str().unwrap();
        let value = &example["value"];
        let input = serde_json::to_vec(value).unwrap();
        let checked = validate(schema, &input);
        if example["valid"].as_bool().unwrap() {
            assert_eq!(checked.unwrap(), *value, "{schema}: {value}");
        } else {
            assert!(checked.is_err(), "{schema}: {value}");
        }
    }
    for example in fixtures["reject_raw"].as_array().unwrap() {
        let schema = example["schema"].as_str().unwrap();
        let raw = if let Some(json) = example["json"].as_str() {
            json.as_bytes().to_vec()
        } else {
            let hex = example["hex"].as_str().unwrap();
            (0..hex.len())
                .step_by(2)
                .map(|offset| u8::from_str_radix(&hex[offset..offset + 2], 16).unwrap())
                .collect()
        };
        assert!(validate(schema, &raw).is_err(), "raw {schema}: {example}");
    }
}

#[test]
fn every_published_route_only_refers_to_published_shapes() {
    let schema: Value = serde_json::from_str(SCHEMA_JSON).unwrap();
    let routes: Value = serde_json::from_str(ROUTES_JSON).unwrap();
    let operations = routes["operations"].as_object().unwrap();
    assert_eq!(routes["version"], API_VERSION);
    assert_eq!(operations.len(), 10);

    for operation in operations.values() {
        let request = &operation["request"];
        let mut shapes = vec![
            &request["body"]["schema"],
            &request["path_schema"],
            &request["query_schema"],
        ];
        for outcome in ["success", "errors"] {
            shapes.extend(
                operation[outcome]
                    .as_object()
                    .unwrap()
                    .values()
                    .map(|response| &response["schema"]),
            );
        }
        for shape in shapes.into_iter().filter_map(Value::as_str) {
            assert!(
                schema["$defs"].get(shape).is_some(),
                "missing schema {shape}"
            );
        }
        if operation["auth"] != "browser_session" {
            assert_eq!(operation["errors"]["401"]["schema"], "Error");
            assert_eq!(operation["errors"]["429"]["schema"], "Error");
        }
    }
    let callback = routes["browser_completion"]["query_schema"]
        .as_str()
        .unwrap();
    assert!(schema["$defs"].get(callback).is_some());
}
