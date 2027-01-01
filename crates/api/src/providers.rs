use project::Project;

use crate::{Address, Row};

pub use project::{LOADER_CONTRACT_VERSION, LoadProvider, LoaderChoice, LoaderImage, OpenSelection, SelectionRequired};

pub(crate) fn provenance(project: &Project) -> impl Iterator<Item = Row> {
    project.loader_choice().into_iter().flat_map(|choice| {
        let image = &choice.image;
        [
            Row::new(None, "Loader", format!("{} v{}", choice.provider, choice.version)),
            Row::new(Some(Address::file(image.offset)), "Selected image",
                format!("#{} {} ({})", image.index, image.architecture, image.identity)),
            Row::new(None, "File coordinates", format!(
                "Source: {} bytes. File addresses are absolute. Image offsets are relative to {:#x}.",
                project.original().len(), image.offset,
            )),
        ]
    })
}
