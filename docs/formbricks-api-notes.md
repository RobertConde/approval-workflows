# Formbricks API Notes

## Webhook Events

Formbricks POSTs to configured webhook URLs on these events:
- `responseCreated`
- `responseUpdated`
- `responseFinished`

### Headers

Every webhook request includes:
- `webhook-id` — unique message UUID
- `webhook-timestamp` — Unix timestamp in seconds
- `webhook-signature` — HMAC-SHA256 signature (if secret configured)

### Signature Verification (Standard Webhooks spec)

Secret format: `whsec_<base64-encoded-bytes>`

```
signed_content = "{webhook-id}.{webhook-timestamp}.{raw-body-string}"
decoded_secret = base64_decode(secret.strip_prefix("whsec_"))
signature      = base64(HMAC-SHA256(decoded_secret, signed_content))
header_value   = "v1,{signature}"
```

**Important:** Use the raw request body as a string — not re-serialized JSON.
Validate that `webhook-timestamp` is within ~5 minutes (replay protection).
Use constant-time comparison to prevent timing attacks.

A Rust crate exists for the Standard Webhooks spec.

### Payload Shape

```json
{
  "event": "responseFinished",
  "webhookId": "<webhook-id>",
  "data": {
    "id": "<response-id>",
    "surveyId": "<survey-id>",
    "displayId": "...",
    "singleUseId": null,
    "createdAt": "2024-01-01T00:00:00Z",
    "updatedAt": "2024-01-01T00:00:00Z",
    "finished": true,
    "data": {
      "<question-id>": "<answer-value>"
    },
    "contact": null,
    "contactAttributes": null,
    "tags": [],
    "variables": {},
    "language": null,
    "endingId": null,
    "meta": {
      "url": "...",
      "userAgent": {},
      "country": "..."
    },
    "ttc": {
      "<question-id>": 1234
    }
  }
}
```

`data.data` is keyed by question ID; values vary by question type (string, number, array).

---

## Management API: Get Response

```
GET https://app.formbricks.com/api/v2/management/responses/{responseId}
x-api-key: <api-key>
```

Response fields: `id`, `surveyId`, `data`, `finished`, `variables`, `ttc`, `meta`, `contactAttributes`, `contactId`, `endingId`, `singleUseId`, `language`, `displayId`, `createdAt`, `updatedAt`.

---

## Data Prefilling (generating pre-filled survey links)

```
https://app.formbricks.com/s/{surveyId}?{questionId}={urlencoded-value}&{questionId2}={value2}
```

- Append `&skipPrefilled=true` to skip past pre-filled questions automatically.
- URL-encode values (spaces, special characters).
- Prefer option IDs over option labels — IDs are stable after publish; labels are not.
- Question IDs are found in the Survey Editor under Advanced Settings for each question.

### Supported answer formats by type
| Question type | Format |
|---|---|
| Open text | URL-encoded string |
| Rating / NPS | Numeric string within valid range |
| Single select | Option label (URL-encoded) or option ID |
| Multi select | Comma-separated labels or IDs (URL-encoded commas) |
| Consent | `accepted` or `dismissed` |
| Picture selection | Comma-separated 1-based indices or option IDs |

---

## Start At Block

```
https://app.formbricks.com/s/{surveyId}?startAt={questionId}
```

Opens the survey at the block containing the given question ID.
If a block has multiple questions, all questions in that block are shown — not just the targeted one.
For single-question targeting, use one question per block.
