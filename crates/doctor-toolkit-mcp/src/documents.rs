//! Routers of the tools about resources as documents
//! ([`crate::tools::document`]).

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{ErrorData, tool, tool_router};

use crate::server::Server;
use crate::tools;

#[tool_router(router = documents_read_router, vis = "pub(crate)")]
impl Server {
    #[tool(
        description = "A resource as the document edit_document changes and the files of a project \
                       hold: a material (shaders, parameters by name, textures as name#hash). \
                       What is not understood is there as it is. As the workspace has it; `path` \
                       narrows it to a part.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn resource_document(
        &self,
        params: Parameters<tools::document::ResourceDocumentParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("resource_document", move |k| {
            tools::document::resource_document(k, params.0)
        })
        .await
    }
}

#[tool_router(router = documents_edit_router, vis = "pub(crate)")]
impl Server {
    #[tool(
        description = "Change values of a resource's document (resource_document) by path: numbers, \
                       colours, textures, items added to lists or taken out. Every copy of the \
                       resource in other streams gets the edits too, since the game uses the copy \
                       it loads first; `this_stream_only` limits it to the given one. One undoable \
                       operation with its diff.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn edit_document(
        &self,
        params: Parameters<tools::document::EditDocumentParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("edit_document", move |k| {
            tools::document::edit_document(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Turn entries of the project (--project) kept as raw data into documents to \
                       read and edit, or back (`to`: raw): projects made before 1.7 have \
                       materials, collision, effects and cover as .bin files. What the entries \
                       build does not change; the workspace neither.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn project_convert(
        &self,
        params: Parameters<tools::document::ProjectConvertParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("project_convert", move |k| {
            tools::document::project_convert(k, params.0)
        })
        .await
    }
}
