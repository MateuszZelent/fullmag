import { sectionMesh, type SectionInput } from "./localMeshSection";

self.onmessage = ({ data }: MessageEvent<SectionInput>) => {
  try {
    const cut = sectionMesh(data);
    self.postMessage(cut, { transfer: [cut.lines.buffer] });
  } catch (error) {
    self.postMessage({ error: error instanceof Error ? error.message : "Section failed." });
  }
};
