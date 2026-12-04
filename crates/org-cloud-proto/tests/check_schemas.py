"""Check the published schemas against the same fixtures as the Rust tests."""
import json
from pathlib import Path

from jsonschema import Draft202012Validator


def reject_number(value):
    raise ValueError(f"invalid numeric token in fixture: {value}")


def parse_integer(value):
    return reject_number(value) if value.startswith("-") else int(value)


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("repeated member")
        result[key] = value
    return result


def check_unicode(value):
    if isinstance(value, str):
        value.encode("utf-8")
    elif isinstance(value, list):
        for item in value:
            check_unicode(item)
    elif isinstance(value, dict):
        for key, item in value.items():
            check_unicode(key)
            check_unicode(item)


def decode_wire(data):
    value = json.loads(
        data.decode("utf-8"),
        object_pairs_hook=unique_object,
        parse_int=parse_integer,
        parse_float=reject_number,
        parse_constant=reject_number,
    )
    check_unicode(value)
    return value


def check_lifecycle(root, manifest):
    lifecycle = json.loads((root / "test-vectors/v1/lifecycle.json").read_text())
    operations = {**manifest["operations"], "browser_completion": manifest["browser_completion"]}
    for case in lifecycle["cases"]:
        for step in case["steps"]:
            if "operation" not in step:
                continue
            route = operations[step["operation"]]
            for response in step.get("expect_responses", [step]):
                status = str(response["status"])
                if "code" in response:
                    assert response["code"] in route["errors"][status]["codes"], case["name"]
                else:
                    untyped_error = route["errors"].get(status, {})
                    assert status in route["success"] or (
                        untyped_error and "codes" not in untyped_error
                    ), case["name"]


def main():
    root = Path(__file__).resolve().parents[1]
    schema = json.loads((root / "schemas/v1/hq-linking.schema.json").read_text())
    manifest = json.loads((root / "schemas/v1/routes.json").read_text())
    vectors = json.loads((root / "test-vectors/v1/wire.json").read_text())
    Draft202012Validator.check_schema(schema)
    for sample in vectors["values"]:
        validation = Draft202012Validator({**schema, "$ref": "#/$defs/" + sample["schema"]})
        assert validation.is_valid(sample["value"]) == sample["valid"], sample
    for sample in vectors["reject_raw"]:
        data = bytes.fromhex(sample["hex"]) if "hex" in sample else sample["json"].encode("utf-8")
        try:
            decode_wire(data)
        except ValueError:
            continue
        raise AssertionError(sample)
    check_lifecycle(root, manifest)
    print(
        f"Draft 2020-12 and route checks passed for {len(vectors['values'])} values, "
        f"{len(vectors['reject_raw'])} lexical refusals, and lifecycle response references."
    )


if __name__ == "__main__":
    main()
