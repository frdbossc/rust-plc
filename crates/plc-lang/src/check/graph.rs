//! Which POU needs which, without recursion: a program can have thousands in a row.

/// The parts of a graph in which everything reaches everything else.
pub struct Components {
    /// The component of each node.
    pub of: Vec<usize>,
    /// The nodes, each behind those that it points to, except within a component.
    pub order: Vec<usize>,
}

/// `edges[a]` has the nodes that `a` points to. This is the algorithm of Tarjan.
pub fn components(edges: &[Vec<usize>]) -> Components {
    const NEW: usize = usize::MAX;
    let count = edges.len();
    let mut number = vec![NEW; count];
    let mut lowest = vec![0; count];
    let mut of = vec![NEW; count];
    let mut order = Vec::with_capacity(count);
    // Nodes without a component yet, and the way to the current node with its next edge.
    let mut waiting = Vec::new();
    let mut way: Vec<(usize, usize)> = Vec::new();
    let (mut next_number, mut next_component) = (0, 0);

    for start in 0..count {
        if number[start] != NEW {
            continue;
        }
        way.push((start, 0));
        while let Some((node, edge)) = way.last_mut() {
            let node = *node;
            if *edge == 0 {
                number[node] = next_number;
                lowest[node] = next_number;
                next_number += 1;
                waiting.push(node);
            }
            if let Some(&target) = edges[node].get(*edge) {
                *edge += 1;
                if number[target] == NEW {
                    way.push((target, 0));
                } else if of[target] == NEW {
                    lowest[node] = lowest[node].min(number[target]);
                }
                continue;
            }
            way.pop();
            if let Some((parent, _)) = way.last() {
                lowest[*parent] = lowest[*parent].min(lowest[node]);
            }
            if lowest[node] == number[node] {
                while let Some(member) = waiting.pop() {
                    of[member] = next_component;
                    order.push(member);
                    if member == node {
                        break;
                    }
                }
                next_component += 1;
            }
        }
    }
    Components { of, order }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_come_first_and_circles_stay_together() {
        //  0 -> 1 -> 2 -> 1, 2 -> 3, 4 -> 4, 5
        let edges = [vec![1], vec![2], vec![1, 3], vec![], vec![4], vec![]];
        let Components { of, order } = components(&edges);
        assert_eq!(of[1], of[2]);
        let parts: std::collections::HashSet<_> = of.iter().collect();
        assert_eq!(parts.len(), 5);
        let place = |node| order.iter().position(|n| *n == node).unwrap();
        assert!(place(3) < place(1) && place(3) < place(2));
        assert!(place(1) < place(0) && place(2) < place(0));
        assert_eq!(order.len(), 6);
    }

    #[test]
    fn a_long_row_does_not_overflow_the_stack() {
        let count = 200_000;
        let edges: Vec<_> = (0..count)
            .map(|i| if i + 1 < count { vec![i + 1] } else { vec![] })
            .collect();
        assert_eq!(components(&edges).order[0], count - 1);
    }
}
