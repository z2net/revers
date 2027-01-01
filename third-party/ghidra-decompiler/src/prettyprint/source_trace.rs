// Revers: source trace for the final unmarked text stream.
use super::{
    BlockMark, Emit, EmitBase, FuncMark, OpMark, Result, SpaceRef, SymbolMark, SyntaxHighlight, TagType,
    TokenRef, TokenSplit, TypeMark, VarnodeMark,
};

pub struct PrintedToken {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) op: Option<OpMark>,
    pub(crate) varnode: Option<VarnodeMark>,
}

pub(super) struct RecordingEmit {
    original: Option<Box<dyn Emit>>,
    tokens: Vec<PrintedToken>,
}

impl RecordingEmit {
    pub(super) fn new(original: Box<dyn Emit>) -> Self {
        Self { original: Some(original), tokens: Vec::new() }
    }

    fn inner(&mut self) -> &mut dyn Emit {
        self.original.as_deref_mut().expect("Recording target")
    }
}

macro_rules! forward {
    ($(fn $name:ident(&mut self $(, $arg:ident: $arg_type:ty)*) $(-> $ret:ty)?;)*) => {
        $(fn $name(&mut self $(, $arg: $arg_type)*) $(-> $ret)? {
            self.inner().$name($($arg),*)
        })*
    };
}

impl Emit for RecordingEmit {
    fn base(&self) -> &EmitBase {
        self.original.as_ref().expect("Recording target").base()
    }

    fn base_mut(&mut self) -> &mut EmitBase {
        self.inner().base_mut()
    }

    fn as_dyn(&mut self) -> &mut dyn Emit {
        self
    }

    fn emits_markup(&self) -> bool {
        false
    }

    fn write_final_token(&mut self, token: &TokenSplit) -> Result<()> {
        let start = self.inner().get_output_stream().len();
        token.print_emit(self.inner())?;
        let op = match token.tagtype {
            TagType::VariT | TagType::OpT | TagType::FnamT | TagType::FieldT | TagType::BitfieldT | TagType::CaseT => {
                token.op
            }
            _ => return Ok(()),
        };
        // The circular queue reuses slots. Only VariT initializes the varnode reference.
        let varnode = match (&token.tagtype, &token.ptr_second) {
            (TagType::VariT, TokenRef::Varnode(mark)) => Some(*mark),
            _ => None,
        };
        let end = self.inner().get_output_stream().len();
        if start < end && (op.is_some() || varnode.is_some()) {
            self.tokens.push(PrintedToken { start, end, op, varnode });
        }
        Ok(())
    }

    fn unwrap_source_trace(&mut self) -> Option<(Box<dyn Emit>, Vec<PrintedToken>)> {
        Some((self.original.take()?, std::mem::take(&mut self.tokens)))
    }

    forward! {
        fn begin_document(&mut self) -> Result<i32>;
        fn end_document(&mut self, id: i32) -> Result<()>;
        fn begin_function(&mut self, function: Option<&FuncMark>) -> Result<i32>;
        fn end_function(&mut self, id: i32) -> Result<()>;
        fn begin_block(&mut self, block: Option<BlockMark>) -> Result<i32>;
        fn end_block(&mut self, id: i32) -> Result<()>;
        fn tag_line(&mut self) -> Result<()>;
        fn tag_line_indent(&mut self, indent: i32) -> Result<()>;
        fn begin_return_type(&mut self, varnode: Option<VarnodeMark>) -> Result<i32>;
        fn end_return_type(&mut self, id: i32) -> Result<()>;
        fn begin_var_decl(&mut self, symbol: Option<SymbolMark>) -> Result<i32>;
        fn end_var_decl(&mut self, id: i32) -> Result<()>;
        fn begin_statement(&mut self, op: Option<OpMark>) -> Result<i32>;
        fn end_statement(&mut self, id: i32) -> Result<()>;
        fn begin_func_proto(&mut self) -> Result<i32>;
        fn end_func_proto(&mut self, id: i32) -> Result<()>;
        fn tag_variable(&mut self, name: &str, hl: SyntaxHighlight, vn: Option<VarnodeMark>, op: Option<OpMark>) -> Result<()>;
        fn tag_op(&mut self, name: &str, hl: SyntaxHighlight, op: Option<OpMark>) -> Result<()>;
        fn tag_func_name(&mut self, name: &str, hl: SyntaxHighlight, fd: Option<&FuncMark>, op: Option<OpMark>) -> Result<()>;
        fn tag_type(&mut self, name: &str, hl: SyntaxHighlight, ty: Option<&TypeMark>) -> Result<()>;
        fn tag_field(&mut self, name: &str, hl: SyntaxHighlight, ty: Option<&TypeMark>, off: i32, op: Option<OpMark>) -> Result<()>;
        fn tag_bit_field(&mut self, name: &str, hl: SyntaxHighlight, ty: Option<&TypeMark>, id: i32, op: Option<OpMark>) -> Result<()>;
        fn tag_comment(&mut self, name: &str, hl: SyntaxHighlight, space: Option<&SpaceRef>, off: u64) -> Result<()>;
        fn tag_label(&mut self, name: &str, hl: SyntaxHighlight, space: Option<&SpaceRef>, off: u64) -> Result<()>;
        fn tag_case_label(&mut self, name: &str, hl: SyntaxHighlight, op: Option<OpMark>, value: u64) -> Result<()>;
        fn print(&mut self, text: &str, hl: SyntaxHighlight) -> Result<()>;
        fn open_paren(&mut self, paren: &str, id: i32) -> Result<i32>;
        fn close_paren(&mut self, paren: &str, id: i32) -> Result<()>;
        fn clear(&mut self);
        fn set_output_stream(&mut self, text: Vec<u8>);
        fn get_output_stream(&mut self) -> &mut Vec<u8>;
        fn flush(&mut self) -> Result<()>;
    }
}
