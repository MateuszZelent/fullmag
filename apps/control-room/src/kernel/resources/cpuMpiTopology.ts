export const MAX_CPU_MPI_NODES = 15;

export function maxRanksPerNode(nodes: number) {
  return nodes === 2 || nodes === 3 ? 2 : 1;
}

export function validCpuMpiTopology(nodes: number, ranksPerNode: number) {
  return Number.isInteger(nodes) && nodes >= 1 && nodes <= MAX_CPU_MPI_NODES
    && Number.isInteger(ranksPerNode) && ranksPerNode >= 1 && ranksPerNode <= maxRanksPerNode(nodes);
}
