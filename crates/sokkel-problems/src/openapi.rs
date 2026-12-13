//! Problems in an OpenAPI document.

use utoipa::openapi::{OpenApi, RefOr, Response};

use crate::CONTENT_TYPE;

/// Mark every response in `api` whose body is the `Problem` schema as
/// `application/problem+json`, the content type the responses are sent
/// with.
///
/// `#[utoipa::path]` lists a response body as `application/json` unless
/// each response says otherwise; call this once on the finished document
/// instead. Responses with other bodies are left as they are.
///
/// ```
/// use sokkel_problems::{Problem, openapi::problem_responses};
/// use utoipa::OpenApi;
///
/// #[utoipa::path(get, path = "/orders/{id}", responses(
///     (status = 200, body = String),
///     (status = 404, body = Problem, description = "`not_found`: no such order"),
/// ))]
/// #[allow(dead_code)]
/// async fn order() {}
///
/// #[derive(OpenApi)]
/// #[openapi(paths(order))]
/// struct Api;
///
/// let mut api = Api::openapi();
/// problem_responses(&mut api);
/// let json = serde_json::to_value(&api)?;
/// let responses = &json["paths"]["/orders/{id}"]["get"]["responses"];
/// assert!(responses["404"]["content"]["application/problem+json"].is_object());
/// assert!(responses["200"]["content"]["text/plain"].is_object());
/// # Ok::<(), serde_json::Error>(())
/// ```
pub fn problem_responses(api: &mut OpenApi) {
    for item in api.paths.paths.values_mut() {
        let operations = [
            &mut item.get,
            &mut item.put,
            &mut item.post,
            &mut item.delete,
            &mut item.options,
            &mut item.head,
            &mut item.patch,
            &mut item.trace,
            &mut item.query,
        ];
        for operation in operations.into_iter().flatten() {
            for response in operation.responses.responses.values_mut() {
                if let RefOr::T(response) = response {
                    relabel(response);
                }
            }
        }
    }
    if let Some(components) = &mut api.components {
        for response in components.responses.values_mut() {
            if let RefOr::T(response) = response {
                relabel(response);
            }
        }
    }
}

/// `application/json` bodies of the `Problem` schema, relabelled.
fn relabel(response: &mut Response) {
    let content = std::mem::take(&mut response.content);
    response.content = content
        .into_iter()
        .map(|(media, body)| {
            let is_problem = matches!(
                &body,
                RefOr::T(c) if matches!(&c.schema, Some(RefOr::Ref(r)) if r.ref_location == "#/components/schemas/Problem")
            );
            if media == "application/json" && is_problem {
                (CONTENT_TYPE.to_owned(), body)
            } else {
                (media, body)
            }
        })
        .collect();
}
