# {{ module }}

{{ project.description }}

## Install

```sh
go get {{ module }}
```

## Quick start

```go
client, err := {{ package_name }}.New{{ client_name }}FromEnv() // reads {{ project.api_key_env }}
if err != nil {
	log.Fatal(err)
}
```

Every method takes a `context.Context` first and options last: `{{ package_name }}.WithIdempotencyKey("..")`,
`{{ package_name }}.WithMaxRetries(0)`, `{{ package_name }}.WithTimeout(..)`, `{{ package_name }}.WithResponseInto(&response)`.
List calls return one page; `ListAutoPaging` walks every item of every page with `for item, err := range ...`.
