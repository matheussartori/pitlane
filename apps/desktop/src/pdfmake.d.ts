// pdfmake's browser build ships no types; the report's PDF (reportpdf.ts) is all that uses it.
declare module "pdfmake/build/pdfmake" {
  interface Pdf {
    getBase64(): Promise<string>;
  }
  const pdfMake: {
    addVirtualFileSystem(vfs: Record<string, string>): void;
    setFonts(fonts: Record<string, Record<"normal" | "bold" | "italics" | "bolditalics", string>>): void;
    createPdf(doc: object): Pdf;
  };
  export default pdfMake;
}
